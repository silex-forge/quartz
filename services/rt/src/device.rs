//! Ce qu'un pilote PCI prend à Basalte : la copie des tables ACPI, la
//! fenêtre ECAM de la MCFG, des pages de périphérique projetées, et le
//! parcours des fonctions (`quartz_pci::scan`) par-dessus.
//!
//! Tout accès à une page projetée passe par [`Region`], qui vérifie
//! chaque décalage : c'est le seul `unsafe` de ce module, avec la lecture
//! de la copie des tables.

use crate::{Line, Say};
use basalte_acpi::PhysicalMemory;
use basalte_acpi::enumerate::CopyView;
use basalte_manifest::start::Grant;
use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, CACHE_UNCACHED, Error, INIT_SELF, Rights, dma_confined,
    handle_close, handle_info, memory_attach, memory_derive, memory_map, memory_unmap,
};
use quartz_pci::{Address, Ecam, Permit, Segment};

/// Taille d'une page.
pub const PAGE: u64 = 4096;
/// Pages projetées par appel au noyau, au plus.
const MAP_PAGES: u64 = 512;

/// Vide les tampons d'écriture combinée : ce qui a été écrit avant est
/// parti avant toute écriture d'après (SDM d'Intel, volume 3, 13.3.1).
#[allow(unsafe_code)]
pub fn drain() {
    // SAFETY: `sfence` ne touche ni mémoire ni registre ; SSE est de base
    // sur x86-64.
    unsafe { core::arch::x86_64::_mm_sfence() }
}

/// Des pages projetées, dont l'accès est vérifié à chaque décalage.
///
/// Ni `Copy` ni `Clone` : [`Region::unmap`] consomme la seule valeur qui
/// donne accès à ces pages, et rien ne peut plus les lire ensuite.
#[derive(Debug)]
pub struct Region {
    va: u64,
    bytes: u64,
    /// Projetée en écriture ; sinon, une écriture ne fait rien.
    writable: bool,
}

impl Region {
    /// Projette les `pages` premières pages de la mémoire `handle` à `va`.
    ///
    /// L'appelant choisit `va` dans une plage qu'il ne donne qu'à une
    /// `Region` à la fois : le noyau refuse une adresse déjà prise.
    ///
    /// # Errors
    ///
    /// Le noyau refuse la projection ; rien ne reste alors projeté.
    pub fn map(handle: u64, va: u64, pages: u64, access: u64) -> Result<Self, Error> {
        let bytes = pages.checked_mul(PAGE).ok_or(Error::InvalidArgument)?;
        va.checked_add(bytes).ok_or(Error::InvalidArgument)?;
        let mut region = Self {
            va,
            bytes: 0,
            writable: access & ACCESS_WRITE != 0,
        };
        while region.bytes < bytes {
            let done = region.bytes / PAGE;
            let count = pages.saturating_sub(done).min(MAP_PAGES);
            let at = va.saturating_add(region.bytes);
            if let Err(error) = memory_map(u64::from(INIT_SELF), handle, at, done, count, access) {
                // Ce qui n'a pas pu l'être empêche de rendre la mémoire :
                // l'appelant fermerait la poignée d'une page projetée, que
                // le noyau garde alors jusqu'à la fin du processus.
                region.unmap()?;
                return Err(error);
            }
            region.bytes = region.bytes.saturating_add(count.saturating_mul(PAGE));
        }
        Ok(region)
    }

    /// Octets projetés.
    #[must_use]
    pub const fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Adresse de `len` octets à `offset`, alignés sur `len`, s'ils sont
    /// dans la région.
    fn address(&self, offset: u64, len: u64) -> Option<usize> {
        let end = offset.checked_add(len)?;
        if end > self.bytes || !offset.is_multiple_of(len) {
            return None;
        }
        usize::try_from(self.va.checked_add(offset)?).ok()
    }

    /// Comme `address`, pour écrire ; `None` aussi si la région n'est
    /// projetée qu'en lecture.
    fn writing(&self, offset: u64, len: u64) -> Option<usize> {
        self.address(offset, len).filter(|_| self.writable)
    }

    /// Lit 32 bits à `offset` ; tout à un hors de la région.
    #[allow(unsafe_code)]
    #[must_use]
    pub fn read32(&self, offset: u64) -> u32 {
        match self.address(offset, 4) {
            // SAFETY: `address` a vérifié que les quatre octets, alignés,
            // sont dans les pages projetées par `map` pour la vie de la
            // région ; une lecture volatile de mémoire de périphérique ou
            // de DMA rend des octets quelconques, jamais un état invalide.
            Some(address) => unsafe {
                core::ptr::with_exposed_provenance::<u32>(address).read_volatile()
            },
            None => u32::MAX,
        }
    }

    /// Écrit 32 bits à `offset` ; rien hors de la région, ni dans une
    /// région en lecture seule.
    #[allow(unsafe_code)]
    pub fn write32(&self, offset: u64, value: u32) {
        if let Some(address) = self.writing(offset, 4) {
            // SAFETY: comme `read32` ; `writing` a vérifié que la région est
            // projetée en écriture, et aucune référence Rust ne vise ces
            // pages.
            unsafe { core::ptr::with_exposed_provenance_mut::<u32>(address).write_volatile(value) }
        }
    }

    /// Lit 64 bits à `offset`, d'un seul accès ; tout à un hors de la
    /// région.
    #[allow(unsafe_code)]
    #[must_use]
    pub fn read64(&self, offset: u64) -> u64 {
        match self.address(offset, 8) {
            // SAFETY: comme `read32`, pour huit octets alignés.
            Some(address) => unsafe {
                core::ptr::with_exposed_provenance::<u64>(address).read_volatile()
            },
            None => u64::MAX,
        }
    }

    /// Écrit 64 bits à `offset`, d'un seul accès ; rien hors de la région, ni
    /// dans une région en lecture seule.
    #[allow(unsafe_code)]
    pub fn write64(&self, offset: u64, value: u64) {
        if let Some(address) = self.writing(offset, 8) {
            // SAFETY: comme `write32`, pour huit octets alignés.
            unsafe { core::ptr::with_exposed_provenance_mut::<u64>(address).write_volatile(value) }
        }
    }

    /// Lit un octet à `offset` ; `0xFF` hors de la région.
    #[must_use]
    pub fn read8(&self, offset: u64) -> u8 {
        let [b0, b1, b2, b3] = self.read32(offset & !3).to_le_bytes();
        match offset & 3 {
            0 => b0,
            1 => b1,
            2 => b2,
            _ => b3,
        }
    }

    /// Lit 16 bits à `offset` ; tout à un hors de la région.
    #[allow(unsafe_code)]
    #[must_use]
    pub fn read16(&self, offset: u64) -> u16 {
        match self.address(offset, 2) {
            // SAFETY: comme `read32`, pour deux octets alignés.
            Some(address) => unsafe {
                core::ptr::with_exposed_provenance::<u16>(address).read_volatile()
            },
            None => u16::MAX,
        }
    }

    /// Écrit 16 bits à `offset` ; rien hors de la région.
    #[allow(unsafe_code)]
    pub fn write16(&self, offset: u64, value: u16) {
        if let Some(address) = self.writing(offset, 2) {
            // SAFETY: comme `write32`, pour deux octets alignés.
            unsafe { core::ptr::with_exposed_provenance_mut::<u16>(address).write_volatile(value) }
        }
    }

    /// Lit un octet à `offset`, par un accès d'un octet ; `0xFF` hors de
    /// la région.
    #[allow(unsafe_code)]
    #[must_use]
    pub fn read8_exact(&self, offset: u64) -> u8 {
        match self.address(offset, 1) {
            // SAFETY: comme `read32`, pour un octet.
            Some(address) => unsafe {
                core::ptr::with_exposed_provenance::<u8>(address).read_volatile()
            },
            None => u8::MAX,
        }
    }

    /// Écrit un octet à `offset` ; rien hors de la région.
    #[allow(unsafe_code)]
    pub fn write8(&self, offset: u64, value: u8) {
        if let Some(address) = self.writing(offset, 1) {
            // SAFETY: comme `write32`, pour un octet.
            unsafe { core::ptr::with_exposed_provenance_mut::<u8>(address).write_volatile(value) }
        }
    }

    /// Copie à `offset` les `len` octets de `source` à `from`, sans passer
    /// par un tampon : de quoi porter une image d'une mémoire partagée à la
    /// carte. Les trois sont des multiples de quatre ; faux, sans rien
    /// écrire, sinon ou si une plage sort de sa région.
    #[must_use]
    pub fn copy(&self, offset: u64, source: &Self, from: u64, len: usize) -> bool {
        let bytes = len as u64;
        let aligned = (offset | from | bytes).is_multiple_of(4);
        if !aligned || !self.writable || !self.holds(offset, len) || !source.holds(from, len) {
            return false;
        }
        // Par huit octets quand les deux côtés s'y prêtent ensemble.
        let wide = (offset ^ from).is_multiple_of(8);
        let mut at: u64 = 0;
        while at < bytes {
            let (to, read) = (offset.saturating_add(at), from.saturating_add(at));
            if wide && to.is_multiple_of(8) && bytes.saturating_sub(at) >= 8 {
                self.write64(to, source.read64(read));
                at = at.saturating_add(8);
            } else {
                self.write32(to, source.read32(read));
                at = at.saturating_add(4);
            }
        }
        true
    }

    /// Copie dans `bytes` ce qui est à `offset`. Chaque champ aligné de 2
    /// ou 4 octets est lu d'un seul accès, jamais déchiré. Faux, sans rien
    /// lire, si la plage sort de la région.
    #[must_use]
    pub fn load(&self, offset: u64, bytes: &mut [u8]) -> bool {
        if !self.holds(offset, bytes.len()) {
            return false;
        }
        let mut at = offset;
        let mut rest = bytes;
        while !rest.is_empty() {
            let step = Self::step(at, rest.len());
            let (head, tail) = rest.split_at_mut(step);
            match head {
                [a, b, c, d] => [*a, *b, *c, *d] = self.read32(at).to_le_bytes(),
                [a, b] => [*a, *b] = self.read16(at).to_le_bytes(),
                [a] => *a = self.read8_exact(at),
                _ => {}
            }
            rest = tail;
            at = at.saturating_add(step as u64);
        }
        true
    }

    /// Copie `bytes` à `offset`, champ aligné par champ aligné comme
    /// [`Region::load`]. Faux, sans rien écrire, si la plage sort de la
    /// région.
    #[must_use]
    pub fn store(&self, offset: u64, bytes: &[u8]) -> bool {
        if !self.writable || !self.holds(offset, bytes.len()) {
            return false;
        }
        let mut at = offset;
        let mut rest = bytes;
        while !rest.is_empty() {
            let step = Self::step(at, rest.len());
            let (head, tail) = rest.split_at(step);
            match *head {
                [a, b, c, d] => self.write32(at, u32::from_le_bytes([a, b, c, d])),
                [a, b] => self.write16(at, u16::from_le_bytes([a, b])),
                [a] => self.write8(at, a),
                _ => {}
            }
            rest = tail;
            at = at.saturating_add(step as u64);
        }
        true
    }

    fn holds(&self, offset: u64, len: usize) -> bool {
        offset
            .checked_add(len as u64)
            .is_some_and(|end| end <= self.bytes)
    }

    /// Le plus grand accès (4, 2 ou 1 octets) aligné à `at` qui tient
    /// dans `left`.
    const fn step(at: u64, left: usize) -> usize {
        if at.is_multiple_of(4) && left >= 4 {
            4
        } else if at.is_multiple_of(2) && left >= 2 {
            2
        } else {
            1
        }
    }

    /// Retire la projection.
    ///
    /// # Errors
    ///
    /// Le noyau refuse : des pages restent projetées, et leur mémoire ne
    /// doit pas être rendue. [`Region::release`] s'en charge.
    pub fn unmap(self) -> Result<(), Error> {
        let pages = self.bytes / PAGE;
        let mut done = 0;
        while done < pages {
            let at = self.va.saturating_add(done.saturating_mul(PAGE));
            match memory_unmap(u64::from(INIT_SELF), at, pages.saturating_sub(done))? {
                0 => return Err(Error::InvalidArgument),
                count => done = done.saturating_add(count),
            }
        }
        Ok(())
    }

    /// Retire la projection, puis ferme `handle`, la poignée de sa mémoire.
    /// Faux si le noyau refuse le retrait : la poignée reste alors ouverte,
    /// et c'est dit au journal.
    pub fn release(self, handle: u64) -> bool {
        match self.unmap() {
            Ok(()) => {
                let _ = handle_close(handle);
                true
            }
            Err(error) => {
                Line::new()
                    .text(b"rt: mapping not removed (")
                    .text(crate::kernel_why(error))
                    .text(b"), its memory kept")
                    .alone();
                false
            }
        }
    }
}

/// Droits d'une page de périphérique, comme le noyau les attend : lire et
/// projeter, écrire aussi si `access` le demande.
fn device_rights(access: u64) -> u64 {
    let read = Rights::READ.union(Rights::MAP);
    crate::rights(if access & ACCESS_WRITE != 0 {
        read.union(Rights::WRITE)
    } else {
        read
    })
}

/// Dérive de la racine des périphériques les pages qui couvrent
/// `[address, address + len)` et les projette à `va`, en lecture et en
/// écriture. Rend la région, le décalage du premier octet demandé, et la
/// poignée dérivée.
///
/// # Errors
///
/// La plage n'est pas dérivable, ou la projection est refusée.
pub fn device(root: u64, address: u64, len: u64, va: u64) -> Result<(Region, u64, u64), Error> {
    derived(root, address, len, va, ACCESS_READ | ACCESS_WRITE)
}

/// Comme [`device`], avec les seuls droits qu'il faut à `access`.
fn derived(
    root: u64,
    address: u64,
    len: u64,
    va: u64,
    access: u64,
) -> Result<(Region, u64, u64), Error> {
    let first = address / PAGE;
    let end = address.checked_add(len).ok_or(Error::InvalidArgument)?;
    let pages = end.div_ceil(PAGE).saturating_sub(first);
    let handle = memory_derive(root, first, pages, device_rights(access), CACHE_UNCACHED)?;
    match Region::map(handle, va, pages, access) {
        Ok(region) => Ok((region, address % PAGE, handle)),
        Err(error) => {
            let _ = handle_close(handle);
            Err(error)
        }
    }
}

/// Une mémoire scellée par le noyau (copie des tables, image de
/// démarrage), projetée en entier en lecture seule.
#[derive(Debug)]
pub struct Sealed {
    va: u64,
    bytes: usize,
}

impl Sealed {
    /// Projette toute la mémoire `handle` à `va` ; l'erreur du noyau s'il
    /// refuse, pour que l'appelant la dise.
    pub fn map(handle: u64, va: u64) -> Result<Self, Error> {
        let info = handle_info(handle, 0)?;
        let bytes = usize::try_from(info.bytes).map_err(|_| Error::InvalidArgument)?;
        Region::map(handle, va, info.bytes / PAGE, ACCESS_READ)?;
        Ok(Self { va, bytes })
    }

    /// Projette à `va` l'entrée de l'image de démarrage que donne
    /// `boot-entry:` (`grant`, tirée du bloc de départ) : `bytes` octets
    /// exactement (la longueur du bloc de départ), sur les seules pages de
    /// cette entrée.
    ///
    /// `Ok(None)` : pas d'entrée à projeter, et c'est un état normal
    /// (capacité retirée du manifeste, entrée absente de cette image, ou
    /// vide). `Err` : l'entrée est là, mais elle ment sur sa longueur ou le
    /// noyau refuse de la projeter (quota trop court pour ses tables de
    /// pages, par exemple) ; l'appelant le dit, jamais comme une entrée
    /// absente (0.39.0 : un manque de mémoire passait pour « pas de
    /// micrologiciel »).
    pub fn map_entry(grant: Option<Grant>, va: u64) -> Result<Option<Self>, EntryRefused> {
        let Some(Grant {
            handle: Some(handle),
            bytes,
            ..
        }) = grant
        else {
            return Ok(None);
        };
        if bytes == 0 {
            return Ok(None);
        }
        let handle = u64::from(handle);
        let info = handle_info(handle, 0).map_err(EntryRefused::Kernel)?;
        let pages = crate::entry::pages(u64::from(bytes), info.bytes).ok_or(EntryRefused::Lying)?;
        Region::map(handle, va, pages, ACCESS_READ).map_err(EntryRefused::Kernel)?;
        Ok(Some(Self {
            va,
            bytes: usize::try_from(bytes).map_err(|_| EntryRefused::Lying)?,
        }))
    }

    /// Les octets projetés.
    #[allow(unsafe_code)]
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        let Ok(address) = usize::try_from(self.va) else {
            return &[];
        };
        // SAFETY: `map` a projeté `bytes` octets en lecture à `va`, jamais
        // retirés ; la mémoire est scellée par le noyau, personne n'y
        // écrit.
        unsafe {
            core::slice::from_raw_parts(
                core::ptr::with_exposed_provenance::<u8>(address),
                self.bytes,
            )
        }
    }
}

/// Pourquoi une entrée de l'image de démarrage donnée n'est pas projetée
/// ([`Sealed::map_entry`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryRefused {
    /// Plus longue que la mémoire qui la porte : un bloc de départ qui
    /// mentirait.
    Lying,
    /// Le noyau refuse de la décrire ou de la projeter.
    Kernel(Error),
}

impl EntryRefused {
    /// La raison, pour le journal.
    #[must_use]
    pub const fn why(self) -> &'static [u8] {
        match self {
            Self::Lying => b"longer than its memory",
            Self::Kernel(error) => crate::kernel_why(error),
        }
    }
}

/// La copie des tables ACPI (`caps = [acpi]`), projetée en lecture.
#[derive(Debug)]
pub struct Tables(Sealed);

impl Tables {
    /// Projette la copie de la poignée `handle` à `va` ; l'erreur du
    /// noyau s'il refuse.
    pub fn map(handle: u64, va: u64) -> Result<Self, Error> {
        Sealed::map(handle, va).map(Self)
    }

    /// La copie, relue et validée.
    #[must_use]
    pub fn view(&self) -> Option<CopyView<'_>> {
        CopyView::parse(self.0.bytes()).ok()
    }
}

/// Fenêtre ECAM du segment 0 lue dans la MCFG de la copie (PCI Firmware
/// 3.3, 4.1.2 : en-tête de 36 octets, 8 réservés, puis des entrées de 16
/// octets) : la première entrée du segment 0. Rend la fenêtre, son premier
/// et son dernier bus.
#[must_use]
pub fn ecam(view: &mut CopyView<'_>) -> Option<(Ecam, u8, u8)> {
    let mcfg = view.find(b"MCFG")?;
    let mut at: u64 = 44;
    // Borné par la longueur de la table, et par 16 entrées.
    for _ in 0..16 {
        let end = at.checked_add(16)?;
        if end > mcfg.len {
            return None;
        }
        let mut entry = [0u8; 16];
        if !view.read(mcfg.addr.checked_add(at)?, &mut entry) {
            return None;
        }
        let [b0, b1, b2, b3, b4, b5, b6, b7, s0, s1, first, last, ..] = entry;
        let base = u64::from_le_bytes([b0, b1, b2, b3, b4, b5, b6, b7]);
        if u16::from_le_bytes([s0, s1]) == 0 && base != 0 {
            return Ecam::new(base, 0, first, last)
                .ok()
                .map(|ecam| (ecam, first, last));
        }
        at = end;
    }
    None
}

/// Les fonctions d'un segment, par les pages ECAM dérivées de la racine
/// des périphériques : une page projetée à la fois, à `va`, en lecture
/// seule sauf sur présentation d'un [`Permit`] ([`Functions::open`]).
#[derive(Debug)]
pub struct Functions {
    root: u64,
    ecam: Ecam,
    va: u64,
    current: Option<(Address, Region, u64)>,
}

impl Functions {
    /// Accès par la racine `root`, une page à la fois projetée à `va`.
    #[must_use]
    pub const fn new(root: u64, ecam: Ecam, va: u64) -> Self {
        Self {
            root,
            ecam,
            va,
            current: None,
        }
    }

    /// Rend la page projetée.
    pub fn release(&mut self) {
        if let Some((_, region, handle)) = self.current.take() {
            region.release(handle);
        }
    }

    /// Adresse physique de la page de configuration de `address` ; `None`
    /// hors de la fenêtre ECAM.
    #[must_use]
    pub const fn config_base(&self, address: Address) -> Option<u64> {
        self.ecam.function_base(address)
    }

    /// La page de configuration de `address`, projetée ; `None` si elle
    /// n'est pas dérivable. En lecture seule, sauf si `write` ; une page
    /// projetée autrement que demandé est rendue d'abord.
    fn page(&mut self, address: Address, write: bool) -> Option<&Region> {
        let held =
            |(at, region, _): &(Address, Region, u64)| *at == address && region.writable == write;
        if !self.current.as_ref().is_some_and(held) {
            self.release();
            let base = self.ecam.function_base(address)?;
            let access = if write {
                ACCESS_READ | ACCESS_WRITE
            } else {
                ACCESS_READ
            };
            let (region, _, handle) = derived(self.root, base, PAGE, self.va, access).ok()?;
            self.current = Some((address, region, handle));
        }
        self.current.as_ref().map(|(_, region, _)| region)
    }

    /// L'espace de configuration de la fonction que `permit` ouvre, en
    /// lecture et en écriture. C'est la seule façon d'en écrire un.
    pub fn open(&mut self, permit: &Permit) -> Option<Config<'_>> {
        self.page(permit.address(), true).map(Config)
    }

    /// Ouvre la mémoire DMA `dma` (droit `DMA`) à la seule fonction que
    /// `permit` ouvre : elle passe dans son propre domaine de l'IOMMU, où
    /// n'entrent que ses mémoires attachées (Basalte 0.18.0,
    /// `memory_attach`). Sans IOMMU, sans effet. La fin de la mémoire l'en
    /// retire. Une carte adoptée n'a pas de [`Permit`] : l'attacher
    /// couperait son balayage.
    ///
    /// # Errors
    ///
    /// Le refus du noyau : `Busy` (déjà attachée), `InvalidArgument` (hors
    /// de l'arène ou de l'ECAM).
    pub fn attach(&self, permit: &Permit, dma: u64) -> Result<(), Error> {
        let config = self
            .config_base(permit.address())
            .ok_or(Error::InvalidArgument)?;
        let page = memory_derive(
            self.root,
            config / PAGE,
            1,
            device_rights(ACCESS_READ | ACCESS_WRITE),
            CACHE_UNCACHED,
        )?;
        let attached = memory_attach(dma, page);
        let _ = handle_close(page);
        attached
    }
}

impl Functions {
    /// Vrai si le noyau dit que toutes les requêtes DMA de la fonction à
    /// `address` sont traduites par une IOMMU en marche (Basalte 0.43.0,
    /// `dma_confined`). Faux aussi hors du bus 0 : « pas prouvé ».
    #[must_use]
    pub fn confined(&self, address: Address) -> bool {
        let Some(config) = self.config_base(address) else {
            return false;
        };
        let rights = device_rights(ACCESS_READ);
        let Ok(page) = memory_derive(self.root, config / PAGE, 1, rights, CACHE_UNCACHED) else {
            return false;
        };
        let confined = dma_confined(page);
        let _ = handle_close(page);
        confined == Ok(true)
    }
}

impl Segment for Functions {
    fn read(&mut self, address: Address, offset: u16) -> u32 {
        self.page(address, false)
            .map_or(u32::MAX, |page| page.read32(u64::from(offset)))
    }
}

/// L'espace de configuration d'une fonction, en lecture et en écriture.
#[derive(Debug, Clone, Copy)]
pub struct Config<'a>(&'a Region);

impl quartz_pci::ConfigAccess for Config<'_> {
    fn read(&mut self, offset: u16) -> u32 {
        self.0.read32(u64::from(offset))
    }

    fn write(&mut self, offset: u16, value: u32) {
        self.0.write32(u64::from(offset), value);
    }
}
