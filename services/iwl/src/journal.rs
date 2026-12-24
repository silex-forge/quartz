// SPDX-License-Identifier: BSD-3-Clause
//! Tout ce que le pilote Wi-Fi d'Intel écrit au journal, et rien ailleurs
//! (`scripts/lignes-wifi.py`), chaque ligne listée par
//! `scripts/lignes-iwl.py` : le journal se lit dans le Terminal. Aucune
//! fonction ne reçoit d'octets : un texte est `'static`, une adresse
//! n'entre que masquée (`Masked`).

use basalte_sys::Error as SysError;
use quartz_iwlwifi::Error;
use quartz_iwlwifi::boot::{Alive, PnvmPlan};
use quartz_iwlwifi::ident::{self, Identity};
use quartz_iwlwifi::init::{
    Bound, ErrorLog, Head, Pnvm as Answer, Ready, Refusal, Step, Stopped, Unread,
};
use quartz_iwlwifi::pnvm::{self, Pnvm};
use quartz_iwlwifi::ucode::{self, Part, Ucode};
use quartz_rt::device::EntryRefused;
use quartz_rt::{Line, Say, entry_refused_line, kernel_why, place, unanswered_line};
use quartz_wire::registry;

/// Une phrase fixe, saut compris.
pub fn say(text: &'static [u8]) {
    quartz_rt::say(text);
}

/// Le service s'arrête, avant toute carte.
pub fn failed(why: &'static [u8]) {
    say(b"iwl: FAILED ");
    say(why);
    say(b"\n");
}

/// Une attente refusée par le noyau.
pub fn wait_refused(error: SysError) {
    Line::new()
        .text(b"iwl: wait refused by the kernel (")
        .text(kernel_why(error))
        .text(b")")
        .say();
}

/// Le gestionnaire de périphériques n'a pas répondu.
pub fn manager_unanswered(error: SysError, waited_ms: u64) {
    unanswered_line(b"iwl", b"device manager", error, waited_ms)
        .text(b", serving none")
        .say();
}

/// Une entrée de l'image est là, mais refusée.
pub fn entry_refused(name: &'static str, refused: EntryRefused) {
    entry_refused_line(b"iwl", name.as_bytes(), refused).say();
}

/// La carte laissée intacte, faute de micrologiciel projeté.
pub fn card_untouched(at: u16, exit: u64) {
    place(Line::new().text(b"iwl: card at "), at)
        .text(b" left untouched, firmware not mapped, exit ")
        .decimal(exit)
        .say();
}

/// Les registres que le noyau a refusé de prendre.
pub fn registers_not_taken(at: u16, error: SysError) {
    place(Line::new().text(b"iwl: FAILED card at "), at)
        .text(b", registers not taken (")
        .text(kernel_why(error))
        .text(b")")
        .say();
}

/// Les registres que le gestionnaire n'a pas donnés.
pub fn registers_not_given(at: u16) {
    place(Line::new().text(b"iwl: card at "), at)
        .text(b" refused (registers not given)")
        .say();
}

/// Les registres donnés, mais pas projetés.
pub fn registers_not_mapped(at: u16, error: SysError) {
    place(Line::new().text(b"iwl: card at "), at)
        .text(b" refused (registers not mapped, ")
        .text(kernel_why(error))
        .text(b")")
        .say();
}

/// Les registres projetés.
pub fn registers(at: u16, bytes: u64) {
    place(Line::new().text(b"iwl: card at "), at)
        .text(b", ")
        .decimal(bytes / 1024)
        .text(b" KiB of registers")
        .say();
}

/// La part DMA, refusée par le noyau.
pub fn dma_failed(error: SysError) {
    Line::new()
        .text(b"iwl: FAILED DMA pages not taken or mapped (")
        .text(kernel_why(error))
        .text(b"), identification only")
        .say();
}

/// La part DMA, projetée.
pub fn dma(at: u16, pages: u64) {
    place(Line::new().text(b"iwl: card at "), at)
        .text(b", ")
        .decimal(pages)
        .text(b" DMA pages")
        .say();
}

/// Le début des lignes du fichier du micrologiciel.
fn file(bytes: usize) -> Line {
    Line::new()
        .text(b"iwl: firmware file, ")
        .decimal(bytes as u64)
        .text(b" bytes")
}

/// Le micrologiciel refusé, et pourquoi.
pub fn firmware_refused(bytes: usize, error: ucode::Error) {
    file(bytes)
        .text(b", refused (")
        .text(file_why(error))
        .text(b")")
        .say();
}

/// Le micrologiciel vérifié, et les pages qu'il demande ; `None` : plus
/// que la part n'en peut tenir. Deux lignes alors : à la suite de la
/// première, le refus passait les 120 octets d'une ligne et perdait sa fin
/// (scripts/lignes-iwl.py).
pub fn firmware(bytes: usize, ucode: &Ucode<'_>, pages: Option<u64>) {
    let line = file(bytes)
        .text(b", version ")
        .decimal(u64::from(ucode.version))
        .text(b", IML ")
        .decimal(ucode.iml.len() as u64)
        .text(b" bytes, sections ")
        .decimal(ucode.count(Part::Lmac) as u64)
        .text(b"/")
        .decimal(ucode.count(Part::Umac) as u64)
        .text(b"/")
        .decimal(ucode.count(Part::Paging) as u64);
    let Some(pages) = pages else {
        line.say();
        Line::new()
            .text(b"iwl: firmware needs more than ")
            .decimal(registry::DMA_PAGES_MAX)
            .text(b" DMA pages, not loaded")
            .say();
        return;
    };
    line.text(b", ").decimal(pages).text(b" DMA pages").say();
}

/// Ce que le SKU de la carte a donné dans le PNVM.
#[derive(Clone, Copy)]
pub enum Chosen<'a> {
    /// Pas de PNVM dans l'image.
    Absent,
    /// Refusé, et pourquoi.
    Refused(pnvm::Error),
    /// Écarté pour laisser place au micrologiciel.
    SetAside,
    /// La partie choisie.
    Part(&'a Pnvm<'a>),
}

/// Le SKU, passé au filtre de l'adresse (`init::said_sku`), et le sort du
/// PNVM.
pub fn chosen(sku: [u32; 3], chosen: Chosen<'_>) {
    let line = sku
        .iter()
        .fold(Line::new().text(b"iwl: SKU"), |line, word| {
            hex(line.text(b" "), *word)
        });
    match chosen {
        Chosen::Absent => line.text(b", no PNVM in the image, J3 not tried"),
        Chosen::Refused(error) => line
            .text(b", PNVM refused (")
            .text(pnvm_why(error))
            .text(b"), J3 not tried"),
        Chosen::SetAside => line.text(b", PNVM set aside, J3 not tried"),
        Chosen::Part(part) => match part.version {
            Some(version) => hex(line.text(b", PNVM version "), version),
            None => line.text(b", PNVM unversioned"),
        }
        .text(b", ")
        .decimal(part.chunks().len() as u64)
        .text(b" pieces, ")
        .decimal(part.bytes() as u64)
        .text(b" bytes"),
    }
    .say();
}

/// Le micrologiciel n'a pas démarré.
pub fn not_started(error: Error) {
    Line::new()
        .text(b"iwl: firmware not started, ")
        .text(why(error))
        .say();
}

/// La carte n'a pas été reconnue.
pub fn not_identified(error: Error) {
    Line::new()
        .text(b"iwl: card not identified, ")
        .text(why(error))
        .text(b", serving none")
        .say();
}

/// La maîtrise du bus coupée par le gestionnaire.
pub fn cut(exit: u64) {
    Line::new()
        .text(b"iwl: bus mastering cut by the device manager, DMA part given back, exit ")
        .decimal(exit)
        .say();
}

/// La maîtrise du bus non coupée, et pourquoi.
pub fn not_cut(error: registry::Error<SysError>) {
    let line = Line::new().text(b"iwl: bus mastering NOT cut (");
    match error {
        registry::Error::Link(error) => line.text(kernel_why(error)),
        registry::Error::Refused(_) => line.text(b"refused"),
        registry::Error::Malformed => line.text(b"answer out of protocol"),
    }
    .text(b"), DMA part kept, serving none")
    .say();
}

/// Écrit ce que la carte a dit d'elle.
pub fn report(identity: &Identity) {
    let line = hex(Line::new().text(b"iwl: hw rev "), identity.hw_rev);
    let line = hex(line.text(b", rf id "), identity.hw_rf_id);
    let line = hex(line.text(b", crf id "), identity.crf_id);
    let line = hex(line.text(b", cnv id "), identity.cnv_id);
    hex(line.text(b", wfpm "), identity.wfpm_id).say();
    match identity.firmware() {
        Ok(name) => Line::new()
            .text(b"iwl: MAC ma, radio gf, firmware ")
            .text(name.as_bytes())
            .say(),
        Err(_) => {
            let other = hex(Line::new().text(b"iwl: MAC type "), identity.mac_type());
            hex(other.text(b", radio type "), identity.rf_type())
                .text(b", not served by this driver")
                .say();
        }
    }
}

/// Écrit ce que le micrologiciel a dit en démarrant.
pub fn report_alive(alive: &Alive) {
    let line = if alive.ok() {
        Line::new().text(b"iwl: firmware ALIVE, LMAC ")
    } else {
        hex(
            Line::new().text(b"iwl: firmware answered status "),
            u32::from(alive.status),
        )
        .text(b", not alive, LMAC ")
    };
    line.decimal(u64::from(alive.major))
        .text(b".")
        .decimal(u64::from(alive.minor))
        .text(if alive.iml_done {
            b", image loader done" as &[u8]
        } else {
            b", image loader not seen"
        })
        // Où la cause ALIVE a été vue : pour trancher « image loader not
        // seen » sur la vraie carte (0.38.3).
        .text(match alive.seen_in {
            (true, true) => b", via INT+MSI-X" as &[u8],
            (true, false) => b", via INT",
            (false, _) => b", via MSI-X",
        })
        .say();
}

/// Dit ce qu'a donné le départ de la carte : « NOT given back » en
/// capitales, que le banc cherche.
pub fn said_left(left: Result<ident::Quiet, Error>) {
    match left {
        Ok(_) => say(b"iwl: card given back (reset, MAC uninitialized)\n"),
        Err(error) => Line::new()
            .text(b"iwl: card NOT given back, ")
            .text(why(error))
            .say(),
    }
}

/// Dit l'accusé de la poignée de main de l'arrêt.
pub fn said_handshake(shaken: bool) {
    if shaken {
        say(b"iwl: reset handshake acknowledged\n");
    } else {
        say(b"iwl: reset handshake not acknowledged in 200 ms\n");
    }
}

/// Dit ce que le filtre de l'adresse a effacé, ou qu'il n'a pas pu passer.
pub fn said_masked(masked: Option<u8>) {
    match masked {
        Some(0) => {}
        Some(count) => Line::new()
            .text(b"iwl: ")
            .decimal(u64::from(count))
            .text(b" diagnostic fields cleared, they held the card's address")
            .say(),
        None => say(b"iwl: diagnostic not checked against the card's address (unread)\n"),
    }
}

/// Écrit pourquoi l'initialisation s'est arrêtée, avec les valeurs que la
/// carte a données : registres de cause et tables d'erreur, descripteur,
/// ou en-tête de trame ; jamais une charge. Pour que le banc suivant
/// tranche en un essai (0.39.0 : « the card answered out of bounds »
/// couvrait aussi une faute du micrologiciel, sans dire laquelle).
pub fn report_stopped(stopped: &Stopped) {
    let fault = matches!(stopped.refusal, Some(Refusal::Fault { .. }));
    Line::new()
        .text(b"iwl: init stopped at ")
        .text(step(stopped.step))
        .text(b", ")
        .text(if fault {
            b"the firmware raised a fault" as &[u8]
        } else {
            why(stopped.cause)
        })
        .say();
    match stopped.refusal {
        Some(Refusal::Fault {
            int,
            msix,
            lmac,
            umac,
        }) => {
            let line = hex(Line::new().text(b"iwl: fault causes, CSR_INT "), int);
            hex(line.text(b", MSI-X "), msix).say();
            report_error_log(b"LMAC", lmac);
            report_error_log(b"UMAC", umac);
        }
        Some(Refusal::Rbid {
            index,
            closed,
            rbid,
        }) => {
            let line = Line::new()
                .text(b"iwl: refused used entry 0x")
                .hex(index)
                .text(b" of 0x")
                .hex(closed);
            hex16(line.text(b", rbid 0x"), rbid).say();
        }
        Some(Refusal::Frame { bound: why, head }) => {
            let line = Line::new()
                .text(b"iwl: refused frame (")
                .text(bound(why))
                .text(b"), rbid 0x")
                .hex(head.buffer);
            let line = hex(line.text(b", len_n_flags "), head.len_n_flags)
                .text(b", group 0x")
                .hex(head.group)
                .text(b", cmd 0x")
                .hex(head.cmd);
            hex16(line.text(b", seq 0x"), head.sequence).say();
        }
        None => {}
    }
    report_last(&stopped.last);
    let line = match stopped.pnvm {
        Some(status) => hex(Line::new().text(b"iwl: PNVM status "), status),
        None => Line::new().text(b"iwl: PNVM not answered"),
    };
    line.text(b", ")
        .decimal(u64::from(stopped.ignored))
        .text(b" frames not awaited")
        .say();
    // Ce que la carte a pu choisir est passé au filtre de son adresse
    // (0.39.0, relecture du correctif, n2).
    said_masked(stopped.masked);
    if stopped.cause != Error::Absent {
        said_handshake(stopped.handshake);
    }
    said_left(stopped.left);
}

/// Écrit ce que la carte a dit à son initialisation. L'adresse MAC n'est
/// jamais écrite entière : ses trois derniers octets sont masqués.
pub fn report_ready(ready: &Ready) {
    match ready.pnvm {
        Answer::NotAsked => say(b"iwl: PNVM not asked (no SKU)\n"),
        // L'état n'a pas de sens connu : Linux ne le lit pas
        // (`iwl_pnvm_complete_fn`), seule la venue de la notification compte.
        Answer::Answered(status) => {
            hex(
                Line::new().text(b"iwl: PNVM given, firmware status "),
                status,
            )
            .say();
        }
    }
    // Passés au filtre de l'adresse avant d'être écrits (relecture, p5).
    said_masked(ready.masked);
    let nvm = &ready.nvm;
    let [v0, v1] = nvm.version.to_be_bytes();
    Line::new()
        .text(b"iwl: INIT_COMPLETE, NVM 0x")
        .hex(v0)
        .hex(v1)
        .text(b", ")
        .decimal(u64::from(nvm.addresses))
        .text(b" addresses, OTP ")
        .text(if nvm.empty_otp {
            b"empty" as &[u8]
        } else {
            b"filled"
        })
        .text(b", ")
        .decimal(u64::from(ready.ignored))
        .text(b" frames not awaited")
        .say();
    let flag = |on: bool, text: &'static [u8]| if on { text } else { b"" as &[u8] };
    let line = Line::new()
        .text(b"iwl: bands")
        .text(flag(nvm.band_2ghz(), b" 2.4"))
        .text(flag(nvm.band_5ghz(), b" 5"))
        .text(b" GHz,")
        .text(flag(nvm.ht(), b" 11n"))
        .text(flag(nvm.vht(), b" 11ac"))
        .text(flag(nvm.he(), b" 11ax"));
    let line = hex(line.text(b", tx chains "), nvm.tx_chains);
    hex(line.text(b", rx chains "), nvm.rx_chains)
        .text(if nvm.lar {
            b", LAR on" as &[u8]
        } else {
            b", LAR off"
        })
        .say();
    Line::new()
        .text(b"iwl: MAC address ")
        .address(ready.mac.masked())
        .say();
}

/// Dit le sort du PNVM de l'image ([`boot::plan`]) : absent, refusé et
/// pourquoi, écarté pour ne pas empêcher le micrologiciel, ou gardé avec
/// les pages de sa plus grande partie (le SKU, qui la choisit, ne vient
/// qu'avec l'ALIVE).
pub fn said_pnvm(file_bytes: Option<usize>, plan: PnvmPlan<'_>, fragmented: bool) {
    let Some(bytes) = file_bytes else {
        say(b"iwl: no PNVM in the boot image\n");
        return;
    };
    let line = Line::new()
        .text(b"iwl: PNVM file, ")
        .decimal(bytes as u64)
        .text(b" bytes");
    match plan {
        PnvmPlan::Refused(error) => line
            .text(b", refused (")
            .text(pnvm_why(error))
            .text(b")")
            .say(),
        PnvmPlan::SetAside(pages) => line
            .text(b", ")
            .decimal(pages as u64)
            .text(b" DMA pages, set aside (part over ")
            .decimal(registry::DMA_PAGES_MAX)
            .text(b")")
            .say(),
        PnvmPlan::Kept(_, pages) => line
            .text(b", up to ")
            .decimal(pages as u64)
            .text(if fragmented {
                b" DMA pages, in pieces" as &[u8]
            } else {
                b" DMA pages, in one block"
            })
            .say(),
        // Jamais : un fichier présent est toujours jugé (`boot::plan`).
        PnvmPlan::Absent => {}
    }
}

/// Ajoute `value` en hexadécimal sur huit chiffres, après « 0x ».
fn hex(line: Line, value: u32) -> Line {
    hex32(line.text(b"0x"), value)
}

/// Ajoute `value` en hexadécimal sur quatre chiffres, sans préfixe.
fn hex16(line: Line, value: u16) -> Line {
    let [high, low] = value.to_be_bytes();
    line.hex(high).hex(low)
}

/// Ajoute `value` en hexadécimal sur huit chiffres, sans préfixe.
fn hex32(line: Line, value: u32) -> Line {
    value
        .to_be_bytes()
        .iter()
        .fold(line, |line, byte| line.hex(*byte))
}

const fn why(error: Error) -> &'static [u8] {
    match error {
        Error::Absent => b"registers all ones, no card",
        Error::Timeout => b"the card did not answer in time",
        Error::Unsupported => b"unknown companion radio",
        Error::Clock => b"a wait was refused",
        Error::Memory => b"the DMA part does not hold the firmware",
        Error::Firmware => b"the card answered out of bounds",
        Error::Master => b"its bus mastering not seen stopped",
        Error::Pnvm => b"no PNVM given for its SKU",
        Error::PnvmReserve => b"its PNVM larger than the pages reserved",
        Error::PnvmPieces => b"its PNVM in one block, not in two pieces",
    }
}

const fn file_why(error: ucode::Error) -> &'static [u8] {
    match error {
        ucode::Error::Short => b"shorter than its header",
        ucode::Error::Magic => b"not an iwlwifi TLV file",
        ucode::Error::Truncated => b"a TLV runs past the end",
        ucode::Error::Section => b"a malformed or misplaced section",
        ucode::Error::TooMany => b"more than 64 sections in a part",
        ucode::Error::Duplicate => b"a repeated IML, paging size or table",
        ucode::Error::Paging => b"a bad paging size",
        ucode::Error::Missing => b"no IML, LMAC or UMAC",
        ucode::Error::DebugAddrs => b"error table addresses of a bad length",
        ucode::Error::Capabilities => b"capabilities of a bad length",
    }
}

const fn pnvm_why(error: pnvm::Error) -> &'static [u8] {
    match error {
        pnvm::Error::Truncated => b"truncated",
        pnvm::Error::Field => b"a field too short",
        pnvm::Error::Orphan => b"data before any SKU",
        pnvm::Error::TooMany => b"more than 64 pieces",
        pnvm::Error::MemDesc => b"memory descriptors, not served",
        pnvm::Error::TooBig => b"more than 128 KiB of data",
        pnvm::Error::NoMatch => b"no part for this card",
    }
}

const fn bound(bound: Bound) -> &'static [u8] {
    match bound {
        Bound::Short => b"shorter than a header",
        Bound::PastBuffer => b"past its buffer",
        Bound::PastReply => b"past the reply",
        Bound::ShortPnvm => b"short PNVM status",
    }
}

const fn step(step: Step) -> &'static [u8] {
    match step {
        Step::Alive => b"ALIVE",
        Step::Restock => b"restock",
        Step::Pnvm => b"PNVM",
        Step::InitConfig => b"INIT_EXTENDED_CFG",
        Step::NvmAccess => b"NVM_ACCESS_COMPLETE",
        Step::InitComplete => b"INIT_COMPLETE",
        Step::NvmInfo => b"NVM_GET_INFO",
        Step::Address => b"MAC address",
    }
}

/// Une table d'erreur du micrologiciel : son code, son adresse, puis ses
/// huit mots suivants ; ou pourquoi elle n'est pas lue.
fn report_error_log(name: &'static [u8], log: Result<ErrorLog, Unread>) {
    let log = match log {
        Ok(log) => log,
        Err(unread) => {
            let line = Line::new().text(b"iwl: ").text(name).text(b" error table ");
            let line = match unread {
                Unread::NoAddress => line.text(b"not given by the ALIVE"),
                Unread::NotInFile(alive) => {
                    hex(line, alive).text(b" not read (the file gives none)")
                }
                Unread::Elsewhere { file, alive } => {
                    hex(hex(line, alive).text(b" not read (the file gives "), file).text(b")")
                }
                Unread::Misaligned => line.text(b"not read (misaligned)"),
                Unread::Access => line.text(b"not read (MAC access refused)"),
            };
            line.say();
            return;
        }
    };
    let [valid, id, rest @ ..] = log.words;
    let line = hex(Line::new().text(b"iwl: ").text(name).text(b" error "), id).text(
        if log.pnvm_missing() {
            b" (PNVM data is missing)" as &[u8]
        } else {
            b""
        },
    );
    let line = hex(line.text(b", table "), log.address);
    hex(line.text(b", valid "), valid).say();
    rest.iter()
        .fold(
            Line::new().text(b"iwl: ").text(name).text(b" words"),
            |words, word| hex(words.text(b" "), *word),
        )
        .say();
}

/// Les en-têtes des dernières trames lues, la plus ancienne d'abord :
/// groupe/numéro, séquence, `len_n_flags`.
fn report_last(last: &[Option<Head>]) {
    let mut line = Line::new().text(b"iwl: last frames");
    let mut any = false;
    for head in last.iter().flatten() {
        line = line
            .text(if any { b", " as &[u8] } else { b" " })
            .hex(head.group)
            .text(b"/")
            .hex(head.cmd)
            .text(b" ");
        line = hex32(hex16(line, head.sequence).text(b" "), head.len_n_flags);
        any = true;
    }
    if !any {
        line = line.text(b" none");
    }
    line.say();
}
