//! Ce que les services de Quartz partagent au-dessus de `basalte-sys`.
//!
//! - [`Buffer`] : le tampon de messages du fil initial (poignées jointes
//!   à un message, poignées acceptées) et le bloc de départ écrit par
//!   `init`. C'est le seul code `unsafe` des services, avec leur point
//!   d'entrée.
//! - [`device`] : ce qu'un pilote PCI prend à Basalte (tables ACPI,
//!   fenêtre ECAM, pages de périphérique projetées).
//! - [`virtio`] : ce que partagent les pilotes virtio sur PCI
//!   (structures dans les registres, pages DMA partagées, remise à zéro,
//!   mise en service d'une file).
//! - [`block`] : le client du protocole des blocs et ce que partagent les
//!   services qui le servent.
//! - [`InputLink`], [`ScreenLink`] et [`InventoryLink`] : les appels au
//!   noyau des clients des
//!   protocoles de `quartz-wire`. Un programme d'un autre dépôt (le
//!   bureau) recopie ces deux réalisations au-dessus de son propre
//!   `basalte-sys`.
#![no_std]

pub mod block;
pub mod device;
mod entry;
pub mod virtio;

use basalte_abi::{BUFFER_HANDLES, BUFFER_RIGHTS};
use basalte_manifest::start::{START_BYTES, StartBlock, start_block_address};
use basalte_manifest::{Cap, StartWord};
use basalte_sys::{
    BUFFER_ACCEPT, Error, Message, ObjectType, Rights, call, call_until, clock_now, debug_write,
    futex_wait, handle_close, handle_duplicate, handle_info, log_write, message_info,
    notification_create, process_exit, spin_delay, thread_yield, wait,
};
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use quartz_wire::delay::{self, Clock, Idle};
use quartz_wire::journal::{Journal, LINE_MAX};
use quartz_wire::screen::Granted;
use quartz_wire::{Call, Words, input, inventory, registry, screen};

/// Taille d'une page.
const PAGE: u64 = 4096;

/// La capacité `log` du service ; 0 tant qu'il n'en a pas (les poignées
/// d'un service commencent à 2).
static LOG: AtomicU64 = AtomicU64::new(0);
/// La ligne en cours du journal de service, rangée entre deux [`say`].
static PENDING: [AtomicU8; LINE_MAX] = [const { AtomicU8::new(0) }; LINE_MAX];
static PENDING_LEN: AtomicUsize = AtomicUsize::new(0);
static CONTINUED: AtomicBool = AtomicBool::new(false);

/// Écrit dans le journal du noyau. Sans journal, le service continue : il
/// ne dépend pas d'être lu.
///
/// Avec la capacité `log` ([`Buffer::open_log`]), par le journal de
/// service, présent dans tout noyau : les morceaux sont assemblés en
/// lignes et le noyau les signe du nom du service dans le manifeste, à la
/// place de celui qui commence la ligne (`quartz_wire::journal`). Une
/// ligne refusée (débit épuisé) est perdue ; le noyau en tient le compte.
/// Sans cette capacité, par l'appel de développement, qu'un noyau livré
/// refuse.
pub fn say(text: &[u8]) {
    let log = LOG.load(Ordering::Relaxed);
    if log == 0 {
        let _ = debug_write(text);
        return;
    }
    let mut pending = [0u8; LINE_MAX];
    let len = PENDING_LEN.load(Ordering::Relaxed).min(LINE_MAX);
    for (byte, kept) in pending.iter_mut().zip(&PENDING).take(len) {
        *byte = kept.load(Ordering::Relaxed);
    }
    let mut journal = Journal::resume(
        pending.get(..len).unwrap_or(&[]),
        CONTINUED.load(Ordering::Relaxed),
    );
    journal.feed(text, &mut |line| {
        let _ = log_write(log, line);
    });
    let rest = journal.pending();
    for (kept, byte) in PENDING.iter().zip(rest) {
        kept.store(*byte, Ordering::Relaxed);
    }
    PENDING_LEN.store(rest.len(), Ordering::Relaxed);
    CONTINUED.store(journal.continued(), Ordering::Relaxed);
}

/// Délai d'un appel au gestionnaire de périphériques : cinq secondes.
///
/// Le gestionnaire sert un appel à la fois, chacun en moins d'une
/// milliseconde (espace de configuration, MSI-X) ; au démarrage, les
/// pilotes réclament ensemble pendant qu'il parcourt encore le PCI, et
/// un gestionnaire relancé le parcourt de nouveau. Cinq secondes gardent
/// cette marge sans KVM, et bornent l'attente d'un gestionnaire muet : le
/// pilote le dit au journal et sert « rien », au lieu de geler.
pub const REGISTRY_TIMEOUT_NS: u64 = 5_000_000_000;

/// L'horloge de Basalte pour [`pause`] : `clock_now`, `spin_delay`, et le
/// sommeil d'un `futex_wait` sur un mot que personne ne réveille.
struct Kernel;

/// Le mot sur lequel [`pause`] dort : toujours à 0, jamais réveillé.
static ASLEEP: AtomicU32 = AtomicU32::new(0);

impl Clock for Kernel {
    type Error = Error;

    fn now(&mut self) -> Result<u64, Error> {
        clock_now(0)
    }

    fn spin(&mut self, ns: u64) -> Result<(), Error> {
        spin_delay(ns)
    }

    fn sleep_until(&mut self, deadline: u64) -> Result<(), Error> {
        match futex_wait(&ASLEEP, 0, deadline) {
            // L'échéance (`TimedOut`) ou une échéance déjà passée
            // (`WouldBlock`) : l'attente reprend dans `delay::pause`.
            Ok(()) | Err(Error::TimedOut | Error::WouldBlock) => Ok(()),
            Err(error) => Err(error),
        }
    }
}

impl Idle for Kernel {
    fn sleep_forever(&mut self) -> Result<(), Error> {
        futex_wait(&ASLEEP, 0, u64::MAX)
    }

    fn yield_now(&mut self) {
        thread_yield();
    }
}

/// Un repos d'une boucle qui ne peut que recommencer
/// (`quartz_wire::delay::rest`) : une seconde de sommeil, sinon une
/// attente sans échéance sur un mot que personne ne réveille, sinon un
/// nombre borné de cessions du cœur.
pub fn rest() -> delay::Rested {
    delay::rest(&mut Kernel)
}

/// Attend au moins `ns` nanosecondes : activement jusqu'à 0,5 ms, en
/// rendant le processeur au-delà (`quartz_wire::delay`) ; rend la durée
/// attendue.
///
/// # Errors
///
/// Ce que l'horloge, `spin_delay` ou `futex_wait` refusent ;
/// `InvalidArgument` au-delà d'une minute (`delay::PAUSE_MAX_NS`).
pub fn pause(ns: u64) -> Result<u64, Error> {
    delay::pause(&mut Kernel, ns).map_err(|error| match error {
        delay::Error::TooLong => Error::InvalidArgument,
        delay::Error::Clock(error) => error,
    })
}

/// Vrai si `error` dit que le service appelé n'a pas répondu : muet
/// jusqu'à l'échéance (`TimedOut`), ou parti pour de bon (`PeerClosed`).
#[must_use]
pub fn unanswered(error: Error) -> bool {
    matches!(error, Error::TimedOut | Error::PeerClosed)
}

/// La ligne du journal d'un service `who` que `whom` n'a pas servi
/// (`error` tel que [`unanswered`] le reconnaît) : muet, `<who>: <whom>
/// does not answer after <n> ms`, la durée attendue mesurée par
/// [`Buffer::call`] ; parti, `<who>: <whom> is gone`. L'appelant y ajoute
/// ce qu'il fait sans lui, et la dit.
#[must_use]
pub fn unanswered_line(who: &[u8], whom: &[u8], error: Error, waited_ms: u64) -> Line {
    let line = Line::new().text(who).text(b": ").text(whom);
    if error == Error::TimedOut {
        line.text(b" does not answer after ")
            .decimal(waited_ms)
            .text(b" ms")
    } else {
        line.text(b" is gone")
    }
}

/// Une erreur du noyau, en clair, pour le journal (`basalte_abi::Error`,
/// toutes nommées : un manque de mémoire ne se confond avec rien).
#[must_use]
pub const fn kernel_why(error: Error) -> &'static [u8] {
    match error {
        Error::InvalidHandle => b"invalid handle",
        Error::WrongType => b"wrong handle type",
        Error::AccessDenied => b"access denied",
        Error::InvalidArgument => b"invalid argument",
        Error::BadAddress => b"bad address",
        Error::QuotaExceeded => b"quota exceeded",
        Error::OutOfMemory => b"out of memory",
        Error::TimedOut => b"timed out",
        Error::PeerClosed => b"peer closed",
        Error::WouldBlock => b"would block",
        Error::BadState => b"bad state",
        Error::TableFull => b"table full",
        Error::NotSupported => b"not supported",
        Error::Busy => b"busy",
        Error::Exhausted => b"exhausted",
        Error::UnknownSyscall => b"unknown syscall",
    }
}

/// La ligne d'un service `who` dont l'entrée `name` de l'image de
/// démarrage est là mais pas projetée (`device::EntryRefused`) :
/// `<who>: FAILED boot entry <name> not mapped (<raison>)`. L'appelant y
/// ajoute ce qu'il fait sans elle, et la dit.
#[must_use]
pub fn entry_refused_line(who: &[u8], name: &[u8], refused: device::EntryRefused) -> Line {
    Line::new()
        .text(who)
        .text(b": FAILED boot entry ")
        .text(name)
        .text(b" not mapped (")
        .text(refused.why())
        .text(b")")
}

/// Ne répond plus jamais, sans calculer : le fil attend une notification
/// que rien ne lève. Pour les scénarios d'un service muet seulement ; sans
/// notification, le service sort avec `code`.
pub fn mute(code: u64) -> ! {
    let Ok(notification) = notification_create() else {
        process_exit(code)
    };
    loop {
        let _ = wait(notification, u64::MAX);
    }
}

/// Droits `rights`, comme le noyau les attend dans un registre.
#[must_use]
pub fn rights(rights: Rights) -> u64 {
    u64::from(rights.bits())
}

/// Le tampon de messages du fil initial d'un service.
#[derive(Debug)]
pub struct Buffer {
    /// Adresse de la page du tampon.
    messages: u64,
    /// Durée du dernier appel à échéance, en ms, de l'horloge du noyau.
    waited_ms: u64,
}

impl Buffer {
    /// Le tampon désigné par le mot de départ ; `None` si `init` n'en a
    /// pas donné.
    ///
    /// # Safety
    ///
    /// `word` est le mot de départ reçu d'`init` par le fil initial, qui
    /// ne construit qu'un `Buffer` : `init` a projeté à cette adresse une
    /// page en lecture et écriture pour la vie du processus, et, à
    /// `start_block_address`, la page du bloc de départ en lecture seule.
    #[allow(unsafe_code)]
    #[must_use]
    pub unsafe fn new(word: u64) -> Option<Self> {
        let messages = StartWord::decode(word).messages;
        if messages == 0 {
            None
        } else {
            Some(Self {
                messages,
                waited_ms: 0,
            })
        }
    }

    /// Octet `offset` de la page à `page`, s'il est dans la page.
    fn address(page: u64, offset: u64) -> Option<*mut u8> {
        if offset >= PAGE {
            return None;
        }
        let address = usize::try_from(page.checked_add(offset)?).ok()?;
        Some(core::ptr::with_exposed_provenance_mut(address))
    }

    #[allow(unsafe_code)]
    fn write(&mut self, at: u64, bytes: &[u8]) {
        for (offset, byte) in (at..).zip(bytes) {
            if let Some(address) = Self::address(self.messages, offset) {
                // SAFETY: l'octet est dans la page du tampon, projetée en
                // écriture pour la vie du processus (contrat de `new`) ;
                // le noyau n'y touche que pendant un appel de ce fil.
                unsafe { address.write_volatile(*byte) };
            }
        }
    }

    #[allow(unsafe_code)]
    fn read<const N: usize>(page: u64, at: u64) -> [u8; N] {
        let mut bytes = [0; N];
        for (offset, byte) in (at..).zip(bytes.iter_mut()) {
            if let Some(address) = Self::address(page, offset) {
                // SAFETY: l'octet est dans une page projetée en lecture
                // pour la vie du processus (contrat de `new`).
                *byte = unsafe { address.read_volatile() };
            }
        }
        bytes
    }

    /// Appelle `endpoint` ; avec `timeout`, à échéance de `timeout` ns à
    /// partir de maintenant (Basalte 0.30.0) : au-delà, `TimedOut`, et
    /// l'appel n'a pas eu lieu s'il était encore en file ; livré, le
    /// service l'a peut-être fait, sa réponse tardive est perdue. Sans
    /// horloge, l'appel n'est pas fait.
    ///
    /// # Errors
    ///
    /// Celles de `call` et de `clock_now`, et `TimedOut`.
    #[allow(unsafe_code)]
    pub fn call(
        &mut self,
        endpoint: u64,
        info: u64,
        words: Words,
        timeout: Option<u64>,
    ) -> Result<Message, Error> {
        let Some(timeout) = timeout else {
            return call(endpoint, info, words);
        };
        let started = clock_now(0)?;
        let deadline = started.saturating_add(timeout);
        // SAFETY: `messages` est la page du tampon de ce fil, projetée en
        // lecture et écriture pour la vie du processus (contrat de `new`) ;
        // `call_until` n'y écrit que le mot de l'échéance, à l'octet 280.
        let answer = unsafe { call_until(self.messages, endpoint, info, words, deadline) };
        self.waited_ms = clock_now(0).map_or(0, |now| now.saturating_sub(started) / 1_000_000);
        answer
    }

    /// Durée du dernier appel à échéance, en ms : ce qu'un service muet a
    /// coûté, pour le journal ([`unanswered_line`]).
    #[must_use]
    pub const fn waited_ms(&self) -> u64 {
        self.waited_ms
    }

    /// Nombre de poignées acceptées dans le prochain message reçu (appel
    /// ou réponse). Le noyau le remet à zéro à chaque message livré.
    pub fn accept(&mut self, handles: u64) {
        self.write(BUFFER_ACCEPT, &handles.to_le_bytes());
    }

    /// Joint `handle` au prochain message envoyé, réduit à `rights`.
    /// L'appel ou la réponse doit annoncer une poignée.
    pub fn attach(&mut self, handle: u64, rights: Rights) {
        // Une poignée qui ne tient pas dans 32 bits n'existe pas : 0 est
        // refusé par le noyau.
        let handle = u32::try_from(handle).unwrap_or(0);
        self.write(BUFFER_HANDLES, &handle.to_le_bytes());
        self.write(BUFFER_RIGHTS, &rights.bits().to_le_bytes());
    }

    /// Première poignée installée par le dernier message reçu.
    #[must_use]
    pub fn received(&self) -> u64 {
        u64::from(u32::from_le_bytes(Self::read(
            self.messages,
            BUFFER_HANDLES,
        )))
    }

    /// Le bloc de départ écrit par `init` ; `None` s'il est faux.
    #[must_use]
    pub fn start_block(&self) -> Option<StartBlock> {
        let bytes: [u8; START_BYTES] = Self::read(start_block_address(self.messages), 0);
        StartBlock::read(&bytes).ok()
    }

    /// Fait passer [`say`] par le journal de service si le manifeste donne
    /// la capacité `log` ; sinon rien ne change. À appeler dès le départ :
    /// ce qui est écrit avant passe par l'appel de développement.
    pub fn open_log(&self) {
        if let Some(log) = self.start_block().and_then(|block| block.handle(Cap::Log)) {
            LOG.store(u64::from(log), Ordering::Relaxed);
        }
    }
}

/// Client du protocole des entrées (`quartz_wire::input`).
#[derive(Debug)]
pub struct InputLink<'a> {
    /// Poignée d'appel vers le pilote (`endpoint:<pilote>` du manifeste).
    pub endpoint: u64,
    /// Notification du client, que le pilote lèvera.
    pub notification: u64,
    /// Tampon de messages du fil.
    pub buffer: &'a mut Buffer,
}

impl input::Link for InputLink<'_> {
    type Error = Error;

    fn call(&mut self, label: u32, words: Words) -> Result<Words, Error> {
        call(self.endpoint, message_info(0, 0, label, false), words).map(|reply| reply.words)
    }

    fn call_with_notification(&mut self, label: u32, words: Words) -> Result<Words, Error> {
        // Un double à part : le message l'emporte, le client garde sa
        // notification.
        let double = handle_duplicate(
            self.notification,
            rights(Rights::SEND.union(Rights::TRANSFER)),
            0,
            0,
        )?;
        self.buffer.attach(double, Rights::SEND);
        let reply = call(self.endpoint, message_info(0, 1, label, false), words);
        if reply.is_err() {
            // Tout ou rien : le double n'est pas parti.
            let _ = handle_close(double);
        }
        reply.map(|reply| reply.words)
    }
}

/// Client du protocole de l'écran (`quartz_wire::screen`), et du
/// registre des périphériques (`quartz_wire::registry`), qui lui emprunte
/// ses appels.
#[derive(Debug)]
pub struct ScreenLink<'a> {
    /// Poignée d'appel vers le pilote (`endpoint:<pilote>` du manifeste).
    pub endpoint: u64,
    /// Tampon de messages du fil.
    pub buffer: &'a mut Buffer,
    /// Délai de chaque appel, en ns ([`Buffer::call`]) ; `None` : aucun.
    /// Un service de Quartz en donne toujours un.
    pub timeout: Option<u64>,
}

impl ScreenLink<'_> {
    /// Un appel à l'étiquette `label` qui joint `sent` poignées (déjà
    /// posées dans le tampon) et accepte une poignée en réponse.
    fn exchange(
        &mut self,
        label: u32,
        words: Words,
        sent: u64,
    ) -> Result<(Words, Option<Granted>), Error> {
        self.buffer.accept(1);
        let reply = self.buffer.call(
            self.endpoint,
            message_info(0, sent, label, false),
            words,
            self.timeout,
        );
        // Un appel refusé laisse le mot posé.
        self.buffer.accept(0);
        let reply = reply?;
        let granted = (Call::from_info(0, reply.info, reply.words).handles == 1).then(|| {
            let handle = self.buffer.received();
            let bytes = match handle_info(handle, 0) {
                Ok(info) if info.word & 0xFF == ObjectType::Memory as u64 => info.bytes,
                _ => 0,
            };
            Granted { handle, bytes }
        });
        Ok((reply.words, granted))
    }
}

impl screen::Link for ScreenLink<'_> {
    type Error = Error;

    fn call_for_handle(
        &mut self,
        label: u32,
        words: Words,
    ) -> Result<(Words, Option<Granted>), Error> {
        self.exchange(label, words, 0)
    }

    fn discard(&mut self, handle: u64) {
        let _ = handle_close(handle);
    }
}

impl registry::Lend for ScreenLink<'_> {
    fn call_lending(
        &mut self,
        label: u32,
        words: Words,
        lent: u64,
    ) -> Result<(Words, Option<Granted>), Error> {
        // Un double en lecture seule part avec l'appel ; l'appelant garde
        // `lent`. Livré, le message a emporté le double ; refusé, il est
        // encore là et il est fermé (aucune poignée n'a été reçue entre
        // les deux : le numéro ne désigne rien d'autre).
        let double = handle_duplicate(lent, rights(Rights::READ.union(Rights::TRANSFER)), 0, 0)?;
        self.buffer.attach(double, Rights::READ);
        let reply = self.exchange(label, words, 1);
        if reply.is_err() {
            let _ = handle_close(double);
        }
        reply
    }
}

/// Client du protocole de l'inventaire (`quartz_wire::inventory`).
#[derive(Debug)]
pub struct InventoryLink {
    /// Poignée d'appel vers le pilote (`endpoint:<pilote>` du manifeste).
    pub endpoint: u64,
}

impl inventory::Link for InventoryLink {
    type Error = Error;

    fn call(&mut self, label: u32, words: Words) -> Result<Words, Error> {
        call(self.endpoint, message_info(0, 0, label, false), words).map(|reply| reply.words)
    }
}

/// Ajoute à `line` l'adresse PCI `address` (bus, périphérique, fonction),
/// écrite `bb:dd.f`.
#[must_use]
pub fn place(line: Line, address: u16) -> Line {
    let [bus, low] = address.to_be_bytes();
    line.hex(bus)
        .text(b":")
        .hex(low >> 3)
        .text(b".")
        .decimal(u64::from(low & 7))
}

/// Une ligne du journal, composée sans allocation, aussi longue qu'une
/// ligne du journal ; un morceau qui dépasse est laissé.
#[derive(Debug)]
pub struct Line {
    bytes: [u8; LINE_MAX],
    len: usize,
}

impl Default for Line {
    fn default() -> Self {
        Self::new()
    }
}

impl Line {
    /// Ligne vide.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            bytes: [0; LINE_MAX],
            len: 0,
        }
    }

    /// Ajoute `text`.
    #[must_use]
    pub fn text(mut self, text: &[u8]) -> Self {
        let end = self.len.saturating_add(text.len());
        if let Some(slot) = self.bytes.get_mut(self.len..end) {
            slot.copy_from_slice(text);
            self.len = end;
        }
        self
    }

    /// Ajoute `value` en deux chiffres hexadécimaux.
    #[must_use]
    pub fn hex(self, value: u8) -> Self {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let digit = |nibble: u8| DIGITS.get(usize::from(nibble)).copied().unwrap_or(b'?');
        self.text(&[digit(value >> 4), digit(value & 15)])
    }

    /// Ajoute `value` en décimal.
    #[must_use]
    pub fn decimal(self, value: u64) -> Self {
        let mut digits = [b'0'; 20];
        let mut rest = value;
        let mut first = digits.len();
        for digit in digits.iter_mut().rev() {
            *digit = b'0'.saturating_add(u8::try_from(rest % 10).unwrap_or(0));
            rest /= 10;
            first = first.saturating_sub(1);
            if rest == 0 {
                break;
            }
        }
        let digits = digits.get(first..).unwrap_or(b"?");
        self.text(digits)
    }

    /// Ajoute `value` en décimal, avec son signe.
    #[must_use]
    pub fn signed(self, value: i64) -> Self {
        self.text(if value < 0 { b"-" } else { b"+" })
            .decimal(value.unsigned_abs())
    }

    /// Les octets de la ligne.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        self.bytes.get(..self.len).unwrap_or(&[])
    }

    /// Écrit la ligne au journal, suivie d'un saut, toujours : une ligne
    /// pleine perd son dernier octet plutôt que son saut, sans quoi elle se
    /// collerait à la suivante (0.38.0 : la ligne du micrologiciel d'iwl,
    /// 96 octets sans son saut, dans un tampon de 96).
    pub fn say(mut self) {
        let end = self.len.min(self.bytes.len().saturating_sub(1));
        if let Some(slot) = self.bytes.get_mut(end) {
            *slot = b'\n';
        }
        self.len = end.saturating_add(1);
        say(self.bytes.get(..self.len).unwrap_or(b"?\n"));
    }
}
