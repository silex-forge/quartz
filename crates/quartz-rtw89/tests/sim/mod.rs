//! Une puce RTL8851B simulée, juste assez pour les séquences de la crate :
//! des registres de 32 bits, le bus série du quartz (XTAL SI), l'efuse
//! lu octet par octet et les bits que la mise sous tension attend.
#![allow(
    dead_code,
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::cast_possible_truncation
)]

use std::collections::BTreeMap;

use quartz_rtw89::{Dma, Host};

pub const SYS_PW_CTRL: u32 = 0x04;
pub const EFUSE_CTRL: u32 = 0x30;
pub const XTAL_SI_CTRL: u32 = 0x270;
pub const IC_PWR_STATE: u32 = 0x3F0;

/// Index hôte et matériel de l'anneau des commandes (CH12).
pub const CH12_IDX: u32 = 0x1080;
/// Base de l'anneau CH12.
pub const CH12_DESA: u32 = 0x1160;
/// État du téléchargement du micrologiciel.
pub const WCPU_FW_CTRL: u32 = 0x1E0;
/// Adresse simulée de la mémoire DMA vue par la carte.
pub const DMA_ADDRESS: u64 = 0x3456_0000;

/// Index hôte et matériel de RXQ.
pub const RXQ_IDX: u32 = 0x1050;
/// Index hôte et matériel de RPQ.
pub const RPQ_IDX: u32 = 0x1054;
/// Index hôte et matériel de l'anneau de données ACH0.
pub const ACH0_IDX: u32 = 0x1058;
/// Index hôte et matériel de l'anneau de gestion CH8.
pub const CH8_IDX: u32 = 0x1078;

/// Un rapport de libération (RPQ) tel que la carte l'écrit : mot de tête
/// (longueur depuis le début du tampon), descripteur court, puis un mot
/// par trame (numéro, file, statut).
pub fn rpp_buffer(entries: &[(u16, u8, u8)]) -> Vec<u8> {
    let mut data = Vec::new();
    for &(seq, qsel, status) in entries {
        let word = u32::from(seq) << 16 | u32::from(status) << 13 | u32::from(qsel) << 8;
        data.extend_from_slice(&word.to_le_bytes());
    }
    let mut out = Vec::new();
    out.extend_from_slice(&(0xC000u32 | (4 + 16 + data.len()) as u32).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&[0; 12]);
    out.extend_from_slice(&data);
    out
}

/// Une trame lue par la puce sur un anneau d'émission (ACH0 ou CH8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TxFrame {
    /// Canal DMA de l'anneau lu (0 : ACH0, 8 : CH8).
    pub channel: u8,
    /// Longueur donnée par le descripteur de l'anneau.
    pub bd_len: usize,
    /// Le descripteur WD : corps puis informations (48 octets).
    pub wd: [u8; 48],
    /// `rtw89_pci_tx_wp_info`.
    pub wp: [u8; 8],
    /// `rtw89_pci_tx_addr_info_32`.
    pub addr: [u8; 8],
    /// La trame que désigne `addr`.
    pub frame: Vec<u8>,
}

impl TxFrame {
    /// Mot `index` du descripteur WD (0-5 : corps, 6-11 : informations).
    pub fn word(&self, index: usize) -> u32 {
        u32::from_le_bytes(self.wd[index * 4..index * 4 + 4].try_into().unwrap())
    }

    /// Numéro du tampon (`seq0` sans `RTW89_PCI_TXWP_VALID`).
    pub fn seq(&self) -> u16 {
        u16::from_le_bytes([self.wp[0], self.wp[1]]) & 0x7FFF
    }

    /// File (`qsel`) du descripteur.
    pub fn qsel(&self) -> u8 {
        (self.word(2) >> 17 & 0x3F) as u8
    }
}

/// Un tampon reçu tel que la carte l'écrit : mot de tête, descripteur
/// court de type `kind` et de PPDU `ppdu`, puis `data`.
pub fn rx_buffer(kind: u32, ppdu: u32, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(0xC000u32 | data.len() as u32).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32 | kind << 24).to_le_bytes());
    out.extend_from_slice(&(ppdu << 4).to_le_bytes());
    out.extend_from_slice(&[0; 8]);
    out.extend_from_slice(data);
    out
}

/// Un message du micrologiciel de la catégorie MAC.
pub fn c2h_buffer(class: u32, func: u32, body: &[u8]) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend_from_slice(&(1 | class << 2 | func << 8).to_le_bytes());
    data.extend_from_slice(&(8 + body.len() as u32).to_le_bytes());
    data.extend_from_slice(body);
    rx_buffer(10, 0, &data)
}

/// Une écriture vue par la puce : adresse, valeur, largeur en octets.
pub type Write = (u32, u32, u8);

/// Un paquet lu par la puce sur l'anneau des commandes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    /// Le descripteur WD (24 octets).
    pub wd: [u8; 24],
    /// Ce qui suit le descripteur.
    pub payload: Vec<u8>,
}

impl Packet {
    pub fn fwdl(&self) -> bool {
        self.wd[2] & 0x10 != 0
    }
}

pub struct Sim {
    pub regs: BTreeMap<u32, u32>,
    pub xtal: [u8; 256],
    pub efuse: Vec<u8>,
    /// Le bus du quartz ne répond plus.
    pub si_stuck: bool,
    /// L'efuse ne se dit jamais prêt.
    pub efuse_stuck: bool,
    /// La puce ne s'allume pas (RDY_SYSPWR jamais levé).
    pub no_power: bool,
    /// La MAC refuse de s'éteindre (APFM_OFFMAC ne retombe pas).
    pub stuck_on: bool,
    /// Toutes les écritures, dans l'ordre.
    pub writes: Vec<Write>,
    /// Microsecondes d'attente demandées.
    pub waited: u64,
    /// Tout est à un : pas de puce derrière le BAR.
    pub dead: bool,
    /// La mémoire DMA, à [`DMA_ADDRESS`].
    pub memory: Vec<u8>,
    pub address: u64,
    /// Registres du PHY PCIe (page, registre) écrits par MDIO.
    pub mdio: BTreeMap<(u16, u16), u16>,
    /// Paquets lus sur l'anneau des commandes, dans l'ordre.
    pub packets: Vec<Packet>,
    /// La puce ne lit un descripteur qu'une lecture de l'index sur deux.
    pub lazy: bool,
    reads: u32,
    /// Le processeur de la carte ne se dit jamais prêt à recevoir.
    pub h2c_silent: bool,
    /// État final du micrologiciel (7 : prêt).
    pub fw_status: u8,
    /// Mises en route du processeur de la carte.
    pub cpu_starts: u32,
    /// Octets de sections attendus et reçus.
    pub expected: usize,
    pub received: usize,
    /// Le micrologiciel tourne : les paquets non bruts sont des commandes.
    pub running: bool,
    /// Commandes H2C reçues : (catégorie, classe, fonction, contenu).
    pub h2c: Vec<(u8, u8, u8, Vec<u8>)>,
    /// Code rendu pour chaque commande (classe, fonction) ; 0 sinon.
    pub refuse: BTreeMap<(u8, u8), u8>,
    /// Le micrologiciel ne répond plus aux commandes.
    pub mute: bool,
    /// Tampons à livrer sur RXQ au départ du balayage.
    pub scan_packets: Vec<Vec<u8>>,
    /// Tampons pas encore livrés, faute de place dans l'anneau.
    pub backlog: std::collections::VecDeque<Vec<u8>>,
    /// Second mot d'en-tête de chaque commande H2C (accusés demandés).
    pub h2c_hdr1: Vec<u32>,
    /// Paquets délestés gardés par le micrologiciel, par numéro.
    pub offloaded: BTreeMap<u8, Vec<u8>>,
    /// Ajouts de paquets encore à refuser (longueur 0 dans la réponse).
    pub pkt_refusals: u32,
    /// Trames lues sur les anneaux ACH0 et CH8, dans l'ordre.
    pub tx: Vec<TxFrame>,
    /// Statut rendu sur RPQ pour chaque trame émise ; aucun rapport sinon.
    pub release: Option<u8>,
    /// Rapports pas encore livrés sur RPQ, faute de place.
    pub rpq_backlog: std::collections::VecDeque<Vec<u8>>,
}

impl Sim {
    pub fn new() -> Self {
        let mut regs = BTreeMap::new();
        // Version CBV (1) aux bits 12 à 15 de SYS_CFG1.
        regs.insert(0xF0, 0x0000_1000);
        // Puce éteinte : RDY_SYSPWR présent, MAC éteint.
        regs.insert(SYS_PW_CTRL, 0x0002_0000);
        let mut xtal = [0u8; 256];
        xtal[0x41] = 0x30;
        Self {
            regs,
            xtal,
            efuse: vec![0xFF; 1536],
            si_stuck: false,
            efuse_stuck: false,
            no_power: false,
            stuck_on: false,
            writes: Vec::new(),
            waited: 0,
            dead: false,
            memory: vec![0xA5; 0x100000],
            address: DMA_ADDRESS,
            mdio: BTreeMap::new(),
            packets: Vec::new(),
            lazy: false,
            reads: 0,
            h2c_silent: false,
            fw_status: 7,
            cpu_starts: 0,
            expected: 0,
            received: 0,
            running: false,
            h2c: Vec::new(),
            refuse: BTreeMap::new(),
            mute: false,
            scan_packets: Vec::new(),
            backlog: std::collections::VecDeque::new(),
            h2c_hdr1: Vec::new(),
            offloaded: BTreeMap::new(),
            pkt_refusals: 0,
            tx: Vec::new(),
            release: None,
            rpq_backlog: std::collections::VecDeque::new(),
        }
        .ready()
    }

    /// Les bits que la puce lève seule : files de la MAC prêtes.
    fn ready(mut self) -> Self {
        self.regs.insert(0x8D00, 3);
        self.regs.insert(0x9100, 3);
        self
    }

    /// Lit le descripteur suivant de l'anneau CH12 et le paquet qu'il
    /// désigne, comme la puce.
    fn consume(&mut self) {
        let index = self.reg(CH12_IDX);
        let host = index & 0xFFFF;
        let hw = (index >> 16) & 0xFFF;
        if hw == host {
            return;
        }
        let base = u64::from(self.reg(CH12_DESA)) | u64::from(self.reg(CH12_DESA + 4)) << 32;
        let bd = (base - self.address) as usize + hw as usize * 8;
        let len = u16::from_le_bytes([self.memory[bd], self.memory[bd + 1]]) as usize;
        let opt = u16::from_le_bytes([self.memory[bd + 2], self.memory[bd + 3]]);
        assert_eq!(opt & 0x4000, 0x4000, "descripteur sans LS");
        let low = u32::from_le_bytes(self.memory[bd + 4..bd + 8].try_into().unwrap());
        let dma = u64::from(low) | u64::from(opt >> 6 & 0xFF) << 32;
        let at = (dma - self.address) as usize;
        let buffer = self.memory[at..at + len].to_vec();
        let mut wd = [0u8; 24];
        wd.copy_from_slice(&buffer[..24]);
        let size = (u32::from_le_bytes(wd[8..12].try_into().unwrap()) & 0x3FFF) as usize;
        assert_eq!(len, 24 + size, "longueur du descripteur");
        let packet = Packet {
            wd,
            payload: buffer[24..].to_vec(),
        };
        self.firmware(&packet);
        self.packets.push(packet);
        let next = (hw + 1) % 256;
        self.regs.insert(CH12_IDX, host | next << 16);
    }

    /// Le processeur de la carte qui reçoit le micrologiciel.
    fn firmware(&mut self, packet: &Packet) {
        if self.running {
            self.command(packet);
            return;
        }
        let ctrl = self.reg(WCPU_FW_CTRL);
        if packet.fwdl() {
            self.received += packet.payload.len();
            if self.expected > 0 && self.received == self.expected {
                let status = u32::from(self.fw_status) << 5;
                self.regs.insert(WCPU_FW_CTRL, ctrl & !0xE0 | status);
            }
            return;
        }
        let header = &packet.payload[8..];
        let count = header[25] as usize;
        self.expected = (0..count)
            .map(|index| {
                let at = 32 + 16 * index + 4;
                let w1 = u32::from_le_bytes(header[at..at + 4].try_into().unwrap());
                (w1 & 0xFF_FFFF) as usize + if w1 >> 28 & 1 == 1 { 8 } else { 0 }
            })
            .sum();
        self.received = 0;
        self.regs.insert(WCPU_FW_CTRL, ctrl | 0x4);
    }

    /// Une commande au micrologiciel en marche : notée, puis acquittée
    /// si elle le demande ; l'ordre de balayage livre `scan_packets`, puis
    /// la fin du balayage.
    fn command(&mut self, packet: &Packet) {
        let hdr0 = u32::from_le_bytes(packet.payload[..4].try_into().unwrap());
        let hdr1 = u32::from_le_bytes(packet.payload[4..8].try_into().unwrap());
        let (cat, class, func, seq) = (
            (hdr0 & 3) as u8,
            (hdr0 >> 2 & 0x3F) as u8,
            (hdr0 >> 8) as u8,
            (hdr0 >> 24) as u8,
        );
        let len = (hdr1 & 0x3FFF) as usize;
        assert_eq!(len, packet.payload.len(), "longueur de l'en-tête H2C");
        let body = packet.payload[8..].to_vec();
        self.h2c.push((cat, class, func, body.clone()));
        self.h2c_hdr1.push(hdr1);
        if self.mute || hdr1 & 1 << 15 == 0 {
            return;
        }
        let status = self.refuse.get(&(class, func)).copied().unwrap_or(0);
        let w2 = u32::from(class) << 2
            | u32::from(func) << 8
            | u32::from(status) << 16
            | u32::from(seq) << 24;
        self.deliver(c2h_buffer(0, 1, &w2.to_le_bytes()));
        if (class, func) == (9, 1) {
            self.packet_offload(&body);
        }
        if (class, func) == (9, 0x17) && body[2] & 0x10 != 0 && status == 0 {
            for raw in std::mem::take(&mut self.scan_packets) {
                self.deliver(raw);
            }
            self.deliver(c2h_buffer(1, 9, &(5u32 << 16).to_le_bytes()));
        }
    }

    /// Délestage d'un paquet (`H2C_FUNC_PACKET_OFLD`) : ajout (0) ou
    /// retrait (1), puis la réponse `PKT_OFLD_RSP` (classe 1, fonction 2)
    /// avec le numéro, l'opération et la longueur (0 : refusé).
    fn packet_offload(&mut self, body: &[u8]) {
        let w0 = u32::from_le_bytes(body[..4].try_into().unwrap());
        let (id, op) = (w0 as u8, (w0 >> 8 & 7) as u8);
        let len = match op {
            0 if self.pkt_refusals > 0 => {
                self.pkt_refusals -= 1;
                0
            }
            0 => {
                let len = (w0 >> 16) as usize;
                assert_eq!(len, body.len() - 4, "longueur du paquet délesté");
                self.offloaded.insert(id, body[4..].to_vec());
                len as u32
            }
            _ => self.offloaded.remove(&id).map_or(0, |p| p.len() as u32),
        };
        let w2 = u32::from(id) | u32::from(op) << 8 | len << 16;
        self.deliver(c2h_buffer(1, 2, &w2.to_le_bytes()));
    }

    /// Livre un tampon sur RXQ, ou le garde s'il n'y a plus de place.
    pub fn deliver(&mut self, raw: Vec<u8>) {
        self.backlog.push_back(raw);
        self.flush();
    }

    /// Écrit ce qui attend dans les tampons libres de RXQ.
    fn flush(&mut self) {
        let mut backlog = std::mem::take(&mut self.backlog);
        self.fill(0, &mut backlog);
        self.backlog = backlog;
    }

    /// Livre un rapport sur RPQ, ou le garde s'il n'y a plus de place.
    pub fn deliver_rpq(&mut self, raw: Vec<u8>) {
        self.rpq_backlog.push_back(raw);
        self.flush_rpq();
    }

    fn flush_rpq(&mut self) {
        let mut backlog = std::mem::take(&mut self.rpq_backlog);
        self.fill(1, &mut backlog);
        self.rpq_backlog = backlog;
    }

    /// Écrit `backlog` dans les tampons libres de la file `queue` (0 : RXQ,
    /// 1 : RPQ).
    fn fill(&mut self, queue: u32, backlog: &mut std::collections::VecDeque<Vec<u8>>) {
        let len = self.reg(0x1020) >> (16 * queue) & 0xFFFF;
        if len == 0 {
            return;
        }
        let (idx, desa) = if queue == 0 {
            (RXQ_IDX, 0x1100)
        } else {
            (RPQ_IDX, 0x1108)
        };
        while let Some(raw) = backlog.front() {
            let index = self.reg(idx);
            let host = index & 0xFFF;
            let hw = (index >> 16) & 0xFFF;
            if (hw + 1) % len == host {
                return;
            }
            let base = u64::from(self.reg(desa));
            let bd = (base - self.address) as usize + hw as usize * 8;
            let size = u16::from_le_bytes([self.memory[bd], self.memory[bd + 1]]) as usize;
            assert!(raw.len() <= size, "tampon trop petit");
            let low = u32::from_le_bytes(self.memory[bd + 4..bd + 8].try_into().unwrap());
            let at = (u64::from(low) - self.address) as usize;
            let raw = backlog.pop_front().unwrap();
            self.memory[at..at + raw.len()].copy_from_slice(&raw);
            self.regs.insert(idx, host | ((hw + 1) % len) << 16);
        }
    }

    /// Lit tout ce que l'hôte a posé sur l'anneau d'émission `idx`, comme
    /// la puce, puis rend un rapport par trame si `release` le dit.
    fn transmit(&mut self, idx: u32, desa: u32, channel: u8) {
        loop {
            let index = self.reg(idx);
            let host = index & 0xFFFF;
            let hw = (index >> 16) & 0xFFF;
            if hw == host {
                return;
            }
            let base = u64::from(self.reg(desa)) | u64::from(self.reg(desa + 4)) << 32;
            let bd = (base - self.address) as usize + hw as usize * 8;
            let len = u16::from_le_bytes([self.memory[bd], self.memory[bd + 1]]) as usize;
            let opt = u16::from_le_bytes([self.memory[bd + 2], self.memory[bd + 3]]);
            assert_eq!(opt & 0x4000, 0x4000, "descripteur sans LS");
            let low = u32::from_le_bytes(self.memory[bd + 4..bd + 8].try_into().unwrap());
            let at = (u64::from(low) - self.address) as usize;
            let page = self.memory[at..at + len].to_vec();
            let body0 = u32::from_le_bytes(page[..4].try_into().unwrap());
            let wd_len = if body0 & 1 << 22 != 0 { 48 } else { 24 };
            assert_eq!(len, wd_len + 16, "longueur du descripteur");
            let mut wd = [0u8; 48];
            wd[..wd_len].copy_from_slice(&page[..wd_len]);
            let wp: [u8; 8] = page[wd_len..wd_len + 8].try_into().unwrap();
            let addr: [u8; 8] = page[wd_len + 8..wd_len + 16].try_into().unwrap();
            let length = u16::from_le_bytes([addr[0], addr[1]]) as usize;
            let option = u16::from_le_bytes([addr[2], addr[3]]);
            assert_eq!(option & 0x803F, 0x8001, "une seule adresse, MSDU_LS");
            let dma = u64::from(u32::from_le_bytes(addr[4..].try_into().unwrap()))
                | u64::from(option >> 6 & 0xFF) << 32;
            let start = (dma - self.address) as usize;
            let frame = self.memory[start..start + length].to_vec();
            let frame = TxFrame {
                channel,
                bd_len: len,
                wd,
                wp,
                addr,
                frame,
            };
            assert_eq!(frame.word(2) & 0x3FFF, length as u32, "TXPKT_SIZE");
            self.regs.insert(idx, host | ((hw + 1) % 256) << 16);
            if let Some(status) = self.release {
                self.deliver_rpq(rpp_buffer(&[(frame.seq(), frame.qsel(), status)]));
            }
            self.tx.push(frame);
        }
    }

    pub fn reg(&self, offset: u32) -> u32 {
        self.regs.get(&offset).copied().unwrap_or(0)
    }

    /// Les écritures à `offset`, dans l'ordre.
    pub fn writes_to(&self, offset: u32) -> Vec<u32> {
        self.writes
            .iter()
            .filter(|(at, _, _)| *at == offset)
            .map(|(_, value, _)| *value)
            .collect()
    }

    fn written(&mut self, offset: u32, value: u32) {
        match offset {
            XTAL_SI_CTRL => {
                if value & 0x8000_0000 == 0 || self.si_stuck {
                    self.regs.insert(offset, value);
                    return;
                }
                let address = (value & 0xFF) as usize;
                let data = ((value >> 8) & 0xFF) as u8;
                let mask = ((value >> 16) & 0xFF) as u8;
                let mode = (value >> 24) & 3;
                let shown = if mode == 1 {
                    self.xtal[address]
                } else {
                    self.xtal[address] = self.xtal[address] & !mask | data & mask;
                    data
                };
                // Le résultat garde l'adresse et la donnée, le bit de
                // demande retombe.
                let kept = (value & 0xFF) | u32::from(shown) << 8;
                self.regs.insert(offset, kept);
            }
            EFUSE_CTRL => {
                let address = ((value >> 16) & 0x7FF) as usize;
                let byte = self.efuse.get(address).copied().unwrap_or(0xFF);
                let ready = if self.efuse_stuck { 0 } else { 0x2000_0000 };
                self.regs
                    .insert(offset, value & !0x2000_00FF | ready | u32::from(byte));
            }
            SYS_PW_CTRL => {
                let mut value = value;
                // APFN_ONMAC (bit 8) : la puce s'allume et retombe le bit.
                if value & 0x100 != 0 {
                    value &= !0x100;
                    let state = self.reg(IC_PWR_STATE) & !0x300 | 0x100;
                    self.regs.insert(IC_PWR_STATE, state);
                }
                // APFM_OFFMAC (bit 9) : la puce s'éteint.
                if value & 0x200 != 0 && !self.stuck_on {
                    value &= !0x200;
                    let state = self.reg(IC_PWR_STATE) & !0x300;
                    self.regs.insert(IC_PWR_STATE, state);
                }
                if self.no_power {
                    value &= !0x0002_0000;
                } else {
                    value |= 0x0002_0000;
                }
                self.regs.insert(offset, value);
            }
            0x88 => {
                self.regs.insert(offset, value);
                let ctrl = self.reg(WCPU_FW_CTRL);
                if value & 2 != 0 && ctrl & 1 != 0 {
                    self.cpu_starts += 1;
                    if !self.h2c_silent {
                        self.regs.insert(WCPU_FW_CTRL, ctrl | 0x2);
                    }
                }
            }
            0x1000 => {
                // RST_BDRAM retombe aussitôt.
                self.regs.insert(offset, value & !0x8);
            }
            0x10A0 => {
                let flags = value & 0x300;
                let address = (value & 0x1F) as u16;
                let page = ((value >> 12) & 3) as u16;
                if flags & 0x100 != 0 {
                    let data = (self.reg(0x10A4) & 0xFFFF) as u16;
                    self.mdio.insert((page, address), data);
                }
                if flags & 0x200 != 0 {
                    let data = self.mdio.get(&(page, address)).copied().unwrap_or(0);
                    let word = self.reg(0x10A4) & 0xFFFF | u32::from(data) << 16;
                    self.regs.insert(0x10A4, word);
                }
                self.regs.insert(offset, value & !0x300);
            }
            RXQ_IDX => {
                let hw = self.reg(RXQ_IDX) & 0x0FFF_0000;
                self.regs.insert(offset, value & 0xFFFF | hw);
                self.flush();
            }
            RPQ_IDX => {
                let hw = self.reg(RPQ_IDX) & 0x0FFF_0000;
                self.regs.insert(offset, value & 0xFFFF | hw);
                self.flush_rpq();
            }
            ACH0_IDX => {
                let hw = self.reg(offset) & 0x0FFF_0000;
                self.regs.insert(offset, value & 0xFFFF | hw);
                self.transmit(ACH0_IDX, 0x1110, 0);
            }
            CH8_IDX => {
                let hw = self.reg(offset) & 0x0FFF_0000;
                self.regs.insert(offset, value & 0xFFFF | hw);
                self.transmit(CH8_IDX, 0x1150, 8);
            }
            CH12_IDX => {
                let hw = self.reg(CH12_IDX) & 0x0FFF_0000;
                self.regs.insert(offset, value & 0xFFFF | hw);
                if !self.lazy {
                    while self.reg(CH12_IDX) & 0xFFFF != (self.reg(CH12_IDX) >> 16) & 0xFFF {
                        self.consume();
                    }
                }
            }
            _ => {
                self.regs.insert(offset, value);
            }
        }
    }

    /// Les octets d'une plage de la mémoire DMA, par adresse de la carte.
    pub fn dma(&self, address: u64, len: usize) -> &[u8] {
        let at = (address - self.address) as usize;
        &self.memory[at..at + len]
    }
}

impl Dma for Sim {
    fn address(&self) -> u64 {
        self.address
    }

    fn size(&self) -> usize {
        self.memory.len()
    }

    fn store(&mut self, offset: usize, bytes: &[u8]) -> bool {
        match self.memory.get_mut(offset..offset + bytes.len()) {
            Some(target) => {
                target.copy_from_slice(bytes);
                true
            }
            None => false,
        }
    }

    fn load(&mut self, offset: usize, bytes: &mut [u8]) -> bool {
        match self.memory.get(offset..offset + bytes.len()) {
            Some(source) => {
                bytes.copy_from_slice(source);
                true
            }
            None => false,
        }
    }
}

impl Host for Sim {
    fn read32(&mut self, offset: u32) -> u32 {
        if self.dead {
            return u32::MAX;
        }
        assert!(
            offset.is_multiple_of(4),
            "lecture de 32 bits mal alignée : {offset:#x}"
        );
        if offset == CH12_IDX && self.lazy {
            self.reads += 1;
            if self.reads.is_multiple_of(2) {
                self.consume();
            }
        }
        self.reg(offset)
    }

    fn read16(&mut self, offset: u32) -> u16 {
        if self.dead {
            return u16::MAX;
        }
        assert!(
            offset.is_multiple_of(2),
            "lecture de 16 bits mal alignée : {offset:#x}"
        );
        let word = self.reg(offset & !3);
        (word >> ((offset & 2) * 8)) as u16
    }

    fn write16(&mut self, offset: u32, value: u16) {
        assert!(
            offset.is_multiple_of(2),
            "écriture de 16 bits mal alignée : {offset:#x}"
        );
        self.writes.push((offset, u32::from(value), 2));
        let aligned = offset & !3;
        let shift = (offset & 2) * 8;
        let word = self.reg(aligned) & !(0xFFFF << shift) | u32::from(value) << shift;
        self.written(aligned, word);
    }

    fn write32(&mut self, offset: u32, value: u32) {
        assert!(
            offset.is_multiple_of(4),
            "écriture de 32 bits mal alignée : {offset:#x}"
        );
        self.writes.push((offset, value, 4));
        self.written(offset, value);
    }

    fn read8(&mut self, offset: u32) -> u8 {
        if self.dead {
            return u8::MAX;
        }
        let word = self.reg(offset & !3);
        (word >> ((offset & 3) * 8)) as u8
    }

    fn write8(&mut self, offset: u32, value: u8) {
        self.writes.push((offset, u32::from(value), 1));
        let aligned = offset & !3;
        let shift = (offset & 3) * 8;
        let word = self.reg(aligned) & !(0xFF << shift) | u32::from(value) << shift;
        self.written(aligned, word);
    }

    fn pause(&mut self, microseconds: u32) {
        self.waited += u64::from(microseconds);
    }
}
