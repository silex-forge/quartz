//! Contrôleur xHCI simulé : registres, anneaux lus et écrits dans les
//! pages DMA du pilote, ports racine, périphériques USB qui répondent aux
//! transferts de contrôle et envoient des rapports.
//!
//! Il est honnête par défaut et sévère : toute adresse que le pilote lui
//! donne doit être dans les pages du pilote, sinon il panique (c'est ce
//! qu'une IOMMU refuserait). Les champs publics de [`Faults`] le rendent
//! défaillant sur commande.

use std::collections::{BTreeMap, VecDeque};

use quartz_xhci::{Host, PAGES};

/// Adresse physique de la première page DMA.
pub const DMA_BASE: u64 = 0x0800_0000;
const OP: u32 = 0x40;
const RT: u32 = 0x1000;
const DB: u32 = 0x2000;
const XECP: u32 = 0x500;
/// Taille du BAR simulé.
pub const BAR: u32 = 0x3000;

/// Un périphérique USB simulé.
#[derive(Debug, Clone)]
pub struct Usb {
    /// Vitesse annoncée par le port : 1 pleine, 2 basse, 3 haute, 4 super.
    pub speed: u32,
    /// Le descripteur de périphérique ; fabricant et produit nuls tant
    /// qu'un essai ne les pose pas.
    pub device: [u8; 18],
    /// Octets de ce descripteur qu'il rend, au plus : un périphérique
    /// fautif s'arrête avant la fin.
    pub device_bytes: usize,
    /// Descripteur de configuration complet.
    pub config: Vec<u8>,
    /// Port USB 3 : actif dès le branchement, sans remise à zéro.
    pub usb3: bool,
    /// Requêtes de contrôle reçues (les huit octets de chaque `SETUP`).
    pub requests: Vec<[u8; 8]>,
    /// Requête (`bRequest`) à laquelle il répond par un blocage.
    pub stall: Option<u8>,
    /// Rapports en attente, par adresse de point de terminaison.
    pub reports: BTreeMap<u8, VecDeque<Vec<u8>>>,
}

impl Usb {
    /// Périphérique à haute vitesse qui porte cette configuration.
    pub fn new(config: Vec<u8>) -> Self {
        Self {
            speed: 3,
            device: [18, 1, 0, 2, 0, 0, 0, 64, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1],
            device_bytes: 18,
            config,
            usb3: false,
            requests: Vec::new(),
            stall: None,
            reports: BTreeMap::new(),
        }
    }

    /// Souris de démarrage : rapports de 4 octets sur le point 1.
    pub fn mouse() -> Self {
        Self::new(vec![
            9, 2, 34, 0, 1, 1, 0, 0xA0, 50, 9, 4, 0, 0, 1, 3, 1, 2, 0, 9, 0x21, 0x11, 1, 0, 1,
            0x22, 52, 0, 7, 5, 0x81, 3, 4, 0, 7,
        ])
    }

    /// Clavier de démarrage : rapports de 8 octets sur le point 1.
    pub fn keyboard() -> Self {
        Self::new(vec![
            9, 2, 34, 0, 1, 1, 0, 0xA0, 50, 9, 4, 0, 0, 1, 3, 1, 1, 0, 9, 0x21, 0x11, 1, 0, 1,
            0x22, 63, 0, 7, 5, 0x81, 3, 8, 0, 7,
        ])
    }

    /// Récepteur : clavier sur le point 1, souris sur le point 2.
    pub fn combo() -> Self {
        Self::new(vec![
            9, 2, 59, 0, 2, 1, 0, 0xA0, 50, 9, 4, 0, 0, 1, 3, 1, 1, 0, 9, 0x21, 0x11, 1, 0, 1,
            0x22, 63, 0, 7, 5, 0x81, 3, 8, 0, 10, 9, 4, 1, 0, 1, 3, 1, 2, 0, 9, 0x21, 0x11, 1, 0,
            1, 0x22, 52, 0, 7, 5, 0x82, 3, 4, 0, 2,
        ])
    }

    /// Clé de stockage : aucune interface de démarrage.
    pub fn storage() -> Self {
        Self::new(vec![
            9, 2, 32, 0, 1, 1, 0, 0x80, 50, 9, 4, 0, 0, 2, 8, 6, 0x50, 0, 7, 5, 0x81, 2, 0, 2, 0,
            7, 5, 0x02, 2, 0, 2, 0,
        ])
    }
}

/// Défauts commandés.
#[derive(Debug, Clone, Default)]
pub struct Faults {
    /// Le contrôleur ne s'arrête jamais.
    pub never_halts: bool,
    /// La remise à zéro ne finit jamais.
    pub reset_stuck: bool,
    /// Il ne répond à aucune commande.
    pub mute: bool,
    /// Le micrologiciel ne rend jamais le contrôleur.
    pub firmware_keeps: bool,
    /// Commande (genre de TRB) refusée avec le code 5.
    pub refuse: Option<u32>,
    /// Un port ne s'active pas après sa remise à zéro.
    pub dead_port: Option<u8>,
}

#[derive(Debug, Clone, Default)]
struct Slot {
    port: u8,
    /// Adresse et cycle de retrait de chaque point de terminaison (`dci`).
    rings: BTreeMap<u32, (u64, bool)>,
    /// Paquet de contrôle évalué.
    pub packet0: u32,
}

/// Le contrôleur simulé et la mémoire DMA du pilote.
#[derive(Debug)]
pub struct Sim {
    pub dma: Vec<[u8; 4096]>,
    /// Décalage ajouté aux adresses physiques (pour les placer haut).
    pub base: u64,
    pub ports: u8,
    pub max_slots: u32,
    pub scratch: u32,
    /// Contextes de 64 octets.
    pub wide: bool,
    /// Adresse sur 64 bits.
    pub ac64: bool,
    /// Le micrologiciel tient le contrôleur.
    pub firmware: bool,
    pub faults: Faults,
    pub devices: BTreeMap<u8, Usb>,
    pub pauses: usize,
    /// Accès du pilote (registres et mémoire), pour borner son travail.
    pub accesses: usize,
    /// Événements émis avec l'interruption validée.
    pub interrupts: usize,
    /// Écritures de 1 dans `PED` : le pilote aurait coupé un port.
    pub ports_cut: usize,
    /// Écritures du contrôleur dans la mémoire DMA (événements, données
    /// des transferts, contextes) : ce qu'un IOMMU verrait passer.
    pub device_writes: usize,
    usbcmd: u32,
    usbsts: u32,
    crcr: u64,
    command: (u64, bool),
    dcbaap: u64,
    config: u32,
    portsc: Vec<u32>,
    iman: u32,
    erstsz: u32,
    erstba: u64,
    erdp: u64,
    event: (usize, bool),
    legacy: u32,
    legacy_control: u32,
    slots: BTreeMap<u32, Slot>,
    resets: usize,
}

const CCS: u32 = 1;
const PED: u32 = 1 << 1;
const PR: u32 = 1 << 4;
const PP: u32 = 1 << 9;
const CSC: u32 = 1 << 17;
const PRC: u32 = 1 << 21;

impl Sim {
    /// Contrôleur de quatre ports, à l'arrêt, tenu par personne.
    pub fn new() -> Self {
        Self {
            dma: vec![[0xA5; 4096]; PAGES],
            base: DMA_BASE,
            ports: 4,
            max_slots: 8,
            scratch: 2,
            wide: false,
            ac64: true,
            firmware: false,
            faults: Faults::default(),
            devices: BTreeMap::new(),
            pauses: 0,
            accesses: 0,
            interrupts: 0,
            ports_cut: 0,
            device_writes: 0,
            usbcmd: 1,
            usbsts: 0,
            crcr: 0,
            command: (0, true),
            dcbaap: 0,
            config: 0,
            portsc: vec![PP; 256],
            iman: 0,
            erstsz: 0,
            erstba: 0,
            erdp: 0,
            event: (0, true),
            legacy: 1,
            legacy_control: 0xE000_E011,
            slots: BTreeMap::new(),
            resets: 0,
        }
    }

    /// Le micrologiciel tient le contrôleur (capacité « Legacy Support »).
    pub fn with_firmware(mut self) -> Self {
        self.firmware = true;
        self.legacy = 1 | 1 << 16;
        self
    }

    /// Lève des bits du registre d'état (erreur du système hôte…).
    pub fn raise(&mut self, bits: u32) {
        self.usbsts |= bits;
    }

    pub fn resets(&self) -> usize {
        self.resets
    }

    pub fn legacy(&self) -> (u32, u32) {
        (self.legacy, self.legacy_control)
    }

    pub fn running(&self) -> bool {
        self.usbcmd & 1 != 0
    }

    pub fn slots_in_use(&self) -> usize {
        self.slots.len()
    }

    /// Les adresses que le contrôleur tient du pilote : tableau des
    /// contextes, anneau des commandes, table des segments d'événements ;
    /// toutes nulles après une remise à zéro.
    pub fn addresses_held(&self) -> [u64; 3] {
        [self.dcbaap, self.crcr, self.erstba]
    }

    /// Paquet de contrôle évalué pour le périphérique du port.
    pub fn packet0(&self, port: u8) -> Option<u32> {
        self.slots
            .values()
            .find(|s| s.port == port)
            .map(|s| s.packet0)
    }

    /// Page et décalage d'une adresse donnée par le pilote ; panique si
    /// elle sort de ses pages.
    fn locate(&self, address: u64, len: usize) -> (usize, usize) {
        let offset = address.checked_sub(self.base).unwrap_or_else(|| {
            panic!("adresse {address:#x} sous les pages DMA du pilote");
        });
        let (page, at) = ((offset / 4096) as usize, (offset % 4096) as usize);
        assert!(
            page < PAGES && at + len <= 4096,
            "adresse {address:#x} (+{len}) hors des pages DMA du pilote"
        );
        (page, at)
    }

    fn get32(&self, address: u64) -> u32 {
        let (page, at) = self.locate(address, 4);
        u32::from_le_bytes(self.dma[page][at..at + 4].try_into().unwrap())
    }

    fn get64(&self, address: u64) -> u64 {
        u64::from(self.get32(address)) | u64::from(self.get32(address + 4)) << 32
    }

    fn put(&mut self, address: u64, bytes: &[u8]) {
        self.device_writes += 1;
        let (page, at) = self.locate(address, bytes.len());
        self.dma[page][at..at + bytes.len()].copy_from_slice(bytes);
    }

    fn trb(&self, address: u64) -> [u32; 4] {
        [
            self.get32(address),
            self.get32(address + 4),
            self.get32(address + 8),
            self.get32(address + 12),
        ]
    }

    /// Range un événement dans l'anneau du pilote.
    pub fn post(&mut self, mut trb: [u32; 4]) {
        if self.usbcmd & 1 == 0 || self.erstba == 0 {
            return;
        }
        let segment = self.get64(self.erstba);
        let size = self.get32(self.erstba + 8) as usize;
        assert!(self.erstsz == 1 && size >= 16, "segment d'événements");
        let (index, cycle) = self.event;
        trb[3] = trb[3] & !1 | u32::from(cycle);
        let at = segment + index as u64 * 16;
        assert!(
            (index + 1) % size != ((self.erdp & !0xF) - segment) as usize / 16,
            "anneau d'événements plein"
        );
        for (word, value) in trb.iter().enumerate() {
            self.put(at + word as u64 * 4, &value.to_le_bytes());
        }
        self.event = if index + 1 == size {
            (0, !cycle)
        } else {
            (index + 1, cycle)
        };
        self.usbsts |= 1 << 3;
        self.iman |= 1;
        if self.iman & 2 != 0 && self.usbcmd & 4 != 0 {
            self.interrupts += 1;
        }
    }

    /// Branche un périphérique.
    pub fn plug(&mut self, port: u8, usb: Usb) {
        let state = &mut self.portsc[usize::from(port)];
        *state |= CCS | CSC;
        if usb.usb3 {
            *state |= PED | usb.speed << 10;
        }
        self.devices.insert(port, usb);
        self.post([u32::from(port) << 24, 0, 1 << 24, 34 << 10]);
    }

    /// Débranche le périphérique d'un port.
    pub fn unplug(&mut self, port: u8) {
        self.devices.remove(&port);
        let state = &mut self.portsc[usize::from(port)];
        *state = *state & !(CCS | PED | 0xF << 10) | CSC;
        self.post([u32::from(port) << 24, 0, 1 << 24, 34 << 10]);
    }

    /// Le périphérique du port envoie un rapport sur ce point de
    /// terminaison.
    pub fn report(&mut self, port: u8, endpoint: u8, bytes: &[u8]) {
        if let Some(usb) = self.devices.get_mut(&port) {
            usb.reports
                .entry(endpoint)
                .or_default()
                .push_back(bytes.to_vec());
        }
        self.deliver();
    }

    /// Suit les liens : le TRB à servir à cette adresse.
    fn follow(&self, (mut at, mut cycle): (u64, bool)) -> Option<(u64, bool, [u32; 4])> {
        for _ in 0..2 {
            let trb = self.trb(at);
            if (trb[3] & 1 != 0) != cycle {
                return None;
            }
            if trb[3] >> 10 & 0x3F != 6 {
                return Some((at, cycle, trb));
            }
            at = u64::from(trb[0]) | u64::from(trb[1]) << 32;
            if trb[3] & 2 != 0 {
                cycle = !cycle;
            }
        }
        panic!("deux liens de suite");
    }

    /// Donne aux transferts d'interruption en attente les rapports prêts.
    fn deliver(&mut self) {
        let slots: Vec<u32> = self.slots.keys().copied().collect();
        for id in slots {
            let port = self.slots[&id].port;
            let dcis: Vec<u32> = self.slots[&id].rings.keys().copied().collect();
            for dci in dcis.into_iter().filter(|dci| *dci != 1) {
                let endpoint = 0x80 | (dci / 2) as u8;
                loop {
                    let ring = self.slots[&id].rings[&dci];
                    let Some((at, cycle, trb)) = self.follow(ring) else {
                        break;
                    };
                    let Some(report) = self
                        .devices
                        .get_mut(&port)
                        .and_then(|usb| usb.reports.get_mut(&endpoint))
                        .and_then(VecDeque::pop_front)
                    else {
                        break;
                    };
                    assert_eq!(trb[3] >> 10 & 0x3F, 1, "transfert normal attendu");
                    let room = (trb[2] & 0x1FFFF) as usize;
                    let sent = report.len().min(room);
                    self.put(u64::from(trb[0]) | u64::from(trb[1]) << 32, &report[..sent]);
                    self.slots
                        .get_mut(&id)
                        .unwrap()
                        .rings
                        .insert(dci, (at + 16, cycle));
                    let code = if sent < room { 13 } else { 1 };
                    self.post([
                        at as u32,
                        (at >> 32) as u32,
                        code << 24 | (room - sent) as u32,
                        32 << 10 | dci << 16 | id << 24,
                    ]);
                }
            }
        }
    }

    fn context(&self) -> u64 {
        if self.wide { 64 } else { 32 }
    }

    /// Lit dans un contexte d'entrée les anneaux des points ajoutés.
    fn adopt(&mut self, id: u32, input: u64) {
        let add = self.get32(input + 4);
        let ctx = self.context();
        let slot_ctx = input + ctx;
        let port = (self.get32(slot_ctx + 4) >> 16 & 0xFF) as u8;
        let slot = self.slots.get_mut(&id).unwrap();
        if add & 1 != 0 {
            slot.port = port;
        }
        for dci in 1..32u32 {
            if add >> dci & 1 != 0 {
                let at = input + ctx * u64::from(dci + 1);
                let dequeue = u64::from(self.get32(at + 8)) | u64::from(self.get32(at + 12)) << 32;
                let packet = self.get32(at + 4) >> 16;
                let slot = self.slots.get_mut(&id).unwrap();
                if dci == 1 {
                    slot.packet0 = packet;
                    slot.rings
                        .entry(1)
                        .or_insert((dequeue & !0xF, dequeue & 1 != 0));
                } else {
                    slot.rings.insert(dci, (dequeue & !0xF, dequeue & 1 != 0));
                }
            }
        }
    }

    fn run_commands(&mut self) {
        if self.faults.mute || self.usbcmd & 1 == 0 {
            return;
        }
        while let Some((at, cycle, trb)) = self.follow(self.command) {
            self.command = (at + 16, cycle);
            let kind = trb[3] >> 10 & 0x3F;
            let mut id = trb[3] >> 24;
            let input = u64::from(trb[0]) | u64::from(trb[1]) << 32;
            let mut code = 1;
            if self.faults.refuse == Some(kind) {
                code = 5;
            } else {
                match kind {
                    9 => match (1..=self.config).find(|id| !self.slots.contains_key(id)) {
                        Some(free) => {
                            id = free;
                            self.slots.insert(free, Slot::default());
                        }
                        None => code = 9,
                    },
                    10 => {
                        if self.slots.remove(&id).is_none() {
                            code = 11;
                        }
                    }
                    11..=13 if self.slots.contains_key(&id) => {
                        assert_eq!(
                            self.get64(self.dcbaap + u64::from(id) * 8) & !0xFFF,
                            self.get64(self.dcbaap + u64::from(id) * 8),
                            "contexte de sortie aligné"
                        );
                        assert_ne!(self.get64(self.dcbaap + u64::from(id) * 8), 0);
                        self.adopt(id, input);
                    }
                    11..=13 => code = 11,
                    _ => code = 5,
                }
            }
            self.post([
                at as u32,
                (at >> 32) as u32,
                code << 24,
                33 << 10 | id << 24,
            ]);
        }
        self.deliver();
    }

    /// Sert les transferts de contrôle en attente d'un emplacement.
    fn run_control(&mut self, id: u32) {
        let Some(port) = self.slots.get(&id).map(|slot| slot.port) else {
            return;
        };
        loop {
            let Some(ring) = self.slots[&id].rings.get(&1).copied() else {
                return;
            };
            let Some((at, cycle, setup)) = self.follow(ring) else {
                return;
            };
            assert_eq!(setup[3] >> 10 & 0x3F, 2, "étape SETUP attendue");
            assert!(
                setup[3] & 1 << 6 != 0 && setup[2] == 8,
                "SETUP immédiat de 8 octets"
            );
            let mut request = [0u8; 8];
            request[..4].copy_from_slice(&setup[0].to_le_bytes());
            request[4..].copy_from_slice(&setup[1].to_le_bytes());
            let length = usize::from(u16::from_le_bytes([request[6], request[7]]));
            let (mut next, mut next_cycle) = (at + 16, cycle);
            let mut data = None;
            if length != 0 {
                let (data_at, data_cycle, trb) = self.follow((next, next_cycle)).unwrap();
                assert_eq!(trb[3] >> 10 & 0x3F, 3, "étape de données attendue");
                assert_eq!(setup[3] >> 16 & 3, 3, "sens annoncé : entrant");
                assert!(trb[3] & 1 << 16 != 0 && trb[2] as usize == length);
                data = Some(u64::from(trb[0]) | u64::from(trb[1]) << 32);
                (next, next_cycle) = (data_at + 16, data_cycle);
            }
            let (status_at, status_cycle, status) = self.follow((next, next_cycle)).unwrap();
            assert_eq!(status[3] >> 10 & 0x3F, 4, "étape d'état attendue");
            assert_eq!(
                status[3] & 1 << 16 != 0,
                length == 0,
                "sens de l'étape d'état"
            );
            self.slots
                .get_mut(&id)
                .unwrap()
                .rings
                .insert(1, (status_at + 16, status_cycle));
            let Some(usb) = self.devices.get_mut(&port) else {
                // Périphérique parti : erreur de transaction.
                self.post([
                    at as u32,
                    (at >> 32) as u32,
                    4 << 24,
                    32 << 10 | 1 << 16 | id << 24,
                ]);
                continue;
            };
            usb.requests.push(request);
            if usb.stall == Some(request[1]) {
                self.post([
                    at as u32,
                    (at >> 32) as u32,
                    6 << 24,
                    32 << 10 | 1 << 16 | id << 24,
                ]);
                continue;
            }
            let answer: Vec<u8> = match (request[0], request[1], request[3]) {
                (0x80, 6, 1) => usb.device[..usb.device_bytes.min(18)].to_vec(),
                (0x80, 6, 2) => usb.config.clone(),
                _ => Vec::new(),
            };
            if let Some(buffer) = data {
                let sent = answer.len().min(length);
                self.put(buffer, &answer[..sent]);
            }
            self.post([
                status_at as u32,
                (status_at >> 32) as u32,
                1 << 24,
                32 << 10 | 1 << 16 | id << 24,
            ]);
        }
    }

    fn reset(&mut self) {
        let keep = (
            std::mem::take(&mut self.dma),
            std::mem::take(&mut self.devices),
            self.faults.clone(),
        );
        let fresh = Self {
            base: self.base,
            ports: self.ports,
            max_slots: self.max_slots,
            scratch: self.scratch,
            wide: self.wide,
            ac64: self.ac64,
            firmware: self.firmware,
            pauses: self.pauses,
            accesses: self.accesses,
            interrupts: self.interrupts,
            ports_cut: self.ports_cut,
            device_writes: self.device_writes,
            legacy: self.legacy,
            legacy_control: self.legacy_control,
            resets: self.resets + 1,
            portsc: self.portsc.clone(),
            ..Self::new()
        };
        *self = fresh;
        (self.dma, self.devices, self.faults) = keep;
        self.usbcmd = 0;
        // Une remise à zéro coupe les ports ; ce qui est branché se
        // présente de nouveau.
        for (port, state) in self.portsc.iter_mut().enumerate() {
            let usb3 = self.devices.get(&(port as u8)).is_some_and(|usb| usb.usb3);
            if !usb3 {
                *state &= !(PED | 0xF << 10);
            }
            if *state & CCS != 0 {
                *state |= CSC;
            }
        }
    }

    fn write_port(&mut self, port: u8, value: u32) {
        let index = usize::from(port);
        if value & PED != 0 {
            self.ports_cut += 1;
            self.portsc[index] &= !PED;
        }
        // Les bits de changement s'effacent en y écrivant 1.
        self.portsc[index] &= !(value & 0x7F << 17);
        self.portsc[index] = self.portsc[index] & !PP | value & PP;
        if value & PR != 0 && self.portsc[index] & CCS != 0 {
            self.portsc[index] |= PRC;
            if self.faults.dead_port != Some(port) {
                let speed = self.devices.get(&port).map_or(0, |usb| usb.speed);
                self.portsc[index] |= PED | speed << 10;
            }
            self.post([u32::from(port) << 24, 0, 1 << 24, 34 << 10]);
        }
    }
}

impl Host for Sim {
    fn read(&mut self, offset: u32) -> u32 {
        self.accesses += 1;
        assert!(
            offset.is_multiple_of(4),
            "registre non aligné : {offset:#x}"
        );
        if offset >= BAR {
            return u32::MAX;
        }
        let split = |value: u64, high: bool| {
            if high {
                (value >> 32) as u32
            } else {
                value as u32
            }
        };
        match offset {
            0x00 => OP | 0x0110 << 16,
            0x04 => self.max_slots | 1 << 8 | u32::from(self.ports) << 24,
            0x08 => (self.scratch >> 5) << 21 | (self.scratch & 0x1F) << 27,
            0x10 => u32::from(self.ac64) | u32::from(self.wide) << 2 | (XECP >> 2) << 16,
            0x14 => DB,
            0x18 => RT,
            XECP => self.legacy,
            o if o == XECP + 4 => self.legacy_control,
            o if o == OP => {
                if self.faults.reset_stuck {
                    self.usbcmd | 2
                } else {
                    self.usbcmd
                }
            }
            o if o == OP + 0x04 => {
                let halted = u32::from(self.usbcmd & 1 == 0 && !self.faults.never_halts);
                self.usbsts | halted
            }
            o if o == OP + 0x08 => 1,
            o if o == OP + 0x38 => self.config,
            o if (OP + 0x400..OP + 0x400 + 0x10 * u32::from(self.ports)).contains(&o) => {
                let port = (o - OP - 0x400) / 0x10 + 1;
                if (o - OP - 0x400).is_multiple_of(0x10) {
                    self.portsc[port as usize]
                } else {
                    0
                }
            }
            o if o == RT + 0x20 => self.iman,
            o if o == RT + 0x38 || o == RT + 0x3C => split(self.erdp, o == RT + 0x3C),
            _ => 0,
        }
    }

    fn write(&mut self, offset: u32, value: u32) {
        self.accesses += 1;
        assert!(
            offset.is_multiple_of(4),
            "registre non aligné : {offset:#x}"
        );
        let join = |old: u64, high: bool| {
            if high {
                old & 0xFFFF_FFFF | u64::from(value) << 32
            } else {
                old & !0xFFFF_FFFF | u64::from(value)
            }
        };
        match offset {
            XECP => {
                self.legacy = self.legacy & !(1 << 24) | value & 1 << 24;
                if value & 1 << 24 != 0 && !self.faults.firmware_keeps {
                    self.legacy &= !(1 << 16);
                }
            }
            o if o == XECP + 4 => {
                // Les états s'effacent en y écrivant 1, le reste s'écrit.
                self.legacy_control =
                    value & 0x1FFF_FFFF | self.legacy_control & !value & 0xE000_0000;
            }
            o if o == OP => {
                if value & 2 != 0 {
                    self.reset();
                } else {
                    self.usbcmd = value;
                }
            }
            o if o == OP + 0x04 => self.usbsts &= !value,
            o if o == OP + 0x18 || o == OP + 0x1C => {
                self.crcr = join(self.crcr, o == OP + 0x1C);
                self.command = (self.crcr & !0x3F, self.crcr & 1 != 0);
            }
            o if o == OP + 0x30 || o == OP + 0x34 => {
                self.dcbaap = join(self.dcbaap, o == OP + 0x34)
            }
            o if o == OP + 0x38 => {
                assert!(
                    value & 0xFF <= self.max_slots,
                    "trop d'emplacements validés"
                );
                self.config = value & 0xFF;
            }
            o if (OP + 0x400..OP + 0x400 + 0x10 * u32::from(self.ports)).contains(&o)
                && (o - OP - 0x400).is_multiple_of(0x10) =>
            {
                self.write_port(((o - OP - 0x400) / 0x10 + 1) as u8, value);
            }
            o if o == RT + 0x20 => self.iman = self.iman & !(value & 1) & 1 | value & 2,
            o if o == RT + 0x28 => self.erstsz = value,
            o if o == RT + 0x30 || o == RT + 0x34 => {
                self.erstba = join(self.erstba, o == RT + 0x34)
            }
            o if o == RT + 0x38 || o == RT + 0x3C => {
                self.erdp = join(self.erdp, o == RT + 0x3C) & !8
            }
            o if o == DB => self.run_commands(),
            o if (DB + 4..DB + 4 * 256).contains(&o) => {
                let id = (o - DB) / 4;
                if value == 1 {
                    self.run_control(id);
                } else {
                    self.deliver();
                }
            }
            _ => {}
        }
    }

    fn physical(&mut self, page: usize) -> u64 {
        assert!(page < PAGES, "page {page} hors du lot");
        self.base + page as u64 * 4096
    }

    fn load(&mut self, page: usize, offset: usize) -> u32 {
        self.accesses += 1;
        assert!(
            page < PAGES && offset.is_multiple_of(4) && offset < 4096,
            "lecture {page}:{offset}"
        );
        u32::from_le_bytes(self.dma[page][offset..offset + 4].try_into().unwrap())
    }

    fn store(&mut self, page: usize, offset: usize, value: u32) {
        self.accesses += 1;
        assert!(
            page < PAGES && offset.is_multiple_of(4) && offset < 4096,
            "écriture {page}:{offset}"
        );
        self.dma[page][offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn pause(&mut self) {
        self.pauses += 1;
    }
}
