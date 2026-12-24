// SPDX-License-Identifier: BSD-3-Clause
// Copyright (C) 2003-2015, 2018-2026 Intel Corporation
// Copyright (C) 2013-2015 Intel Mobile Communications GmbH
// Copyright (C) 2015-2017 Intel Deutschland GmbH
//! Service de Basalte : le pilote Wi-Fi de la carte Intel AX211 CNVi
//! (`8086:7e40`), porté d'`iwlwifi`. Jalons J1 (identification) et J2
//! (micrologiciel chargé jusqu'à ALIVE).
//!
//! Il lit d'abord le micrologiciel, s'il y en a un : la seule entrée
//! `iwl_ucode` de l'image (`boot-entry:`), une fenêtre en lecture seule de
//! sa longueur exacte, vérifiée comme un fichier hostile
//! (`quartz_iwlwifi::ucode`) ; il en tire le nombre de pages DMA qu'il
//! faut. Il réclame au gestionnaire de périphériques la carte de son droit
//! (`registry:0x03028000`, l'AX211 seule) avec cette part de l'arène DMA,
//! en projette le BAR 0, prend la carte, lit la MAC, la radio et le module
//! radio compagnon (`quartz_iwlwifi::ident`), et la rend. Si la carte est
//! la paire « ma » B0 / « gf » A0 et que le micrologiciel est là, il le
//! démarre (`quartz_iwlwifi::boot`) jusqu'à son ALIVE, l'écrit au journal,
//! puis rend la carte comme Linux quand son pilote s'en va
//! (`ident::leave`). Il répond ensuite « en panne » à tout appel.
#![no_std]
#![no_main]
// Un nom réemployé pour une autre valeur a donné à la part DMA la taille
// des registres (0.38.0) : interdit dans ce service.
#![deny(clippy::shadow_unrelated)]

mod journal;

use basalte_manifest::Cap;
use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, INFO_NOTIFICATION, handle_close, memory_physical, message_info,
    process_exit, receive, reply,
};
use journal::Chosen;
use quartz_iwlwifi::boot::{self, Alive, PnvmPlan};
use quartz_iwlwifi::ident::{self, Identity};
use quartz_iwlwifi::init;
use quartz_iwlwifi::pnvm::{self, Pnvm};
use quartz_iwlwifi::ucode::Ucode;
use quartz_iwlwifi::{Dma, Error, Host};
use quartz_rt::device::{PAGE, Region, Sealed};
use quartz_rt::{Buffer, REGISTRY_TIMEOUT_NS, ScreenLink, unanswered};
use quartz_wire::delay::Rested;
use quartz_wire::frames;
use quartz_wire::registry::{self, Claim, What};

/// Classe, sous-classe et interface d'un contrôleur réseau « autre ».
const CLASS_WIRELESS: u32 = 0x02_80_00;
/// Contrôleurs examinés, au plus.
const CARDS: u64 = 4;
/// Pages des registres projetées, au plus : le BAR 0 fait 16 Kio.
const REGISTER_PAGES: u64 = 4;
/// Adresse des registres projetés.
const REGISTERS_VA: u64 = 372 << 30;
/// Adresse de la part DMA projetée.
const DMA_VA: u64 = 376 << 30;
/// Adresse de la fenêtre sur le micrologiciel.
const IMAGE_VA: u64 = 380 << 30;
/// Entrée de l'image qui porte le micrologiciel
/// (`iwlwifi-ma-b0-gf-a0-89.ucode`), posée par l'assemblage, jamais par
/// le dépôt.
const FIRMWARE_ENTRY: &str = "iwl_ucode";
/// Adresse de la fenêtre sur le PNVM.
const PNVM_VA: u64 = 384 << 30;
/// Entrée de l'image qui porte le PNVM (`iwlwifi-ma-b0-gf-a0.pnvm`),
/// posée par l'assemblage comme le micrologiciel, jamais par le dépôt.
const PNVM_ENTRY: &str = "iwl_pnvm";
/// La part DMA projetée et son adresse de bus.
type DmaPart = (Region, u64);

/// Code de sortie : appel au noyau refusé.
const EXIT_KERNEL: u64 = 4;
/// Code de sortie : la carte n'a pas confirmé son arrêt ; sa maîtrise du
/// bus coupée par le gestionnaire, la part DMA rendue en sortant.
const EXIT_LIVE: u64 = 5;

/// La part DMA montrée à la carte, et ce qui permet de la rendre (0.39.0,
/// relecture du correctif, n3). Après la réclamation, toute sortie passe
/// par [`part::exit`], qui demande un [`part::Clear`] : aucune carte ne peut
/// plus écrire dans sa part. Ce n'est pas le type seul qui le garantit
/// (relecture de b054d21, p1) : `Clear::untouched` reste appelable par tout
/// le service, et `Region` n'est qu'une adresse ; c'est le flot de
/// `basalte_main`, que `scripts/lignes-iwl.py` vérifie (aucun `fail` ni
/// `process_exit` hors de leurs fonctions permises, `untouched` seulement
/// là où aucune adresse de la part n'a été donnée à la carte). Une carte qui n'a pas confirmé son arrêt
/// laisse un [`part::Shown`], qui ne se rend qu'une fois sa maîtrise du bus
/// coupée par le gestionnaire ; sinon le service garde la part pour
/// toujours, sans jamais sortir.
mod part {
    use basalte_sys::process_exit;
    use quartz_iwlwifi::Error;
    use quartz_iwlwifi::ident::Quiet;
    use quartz_rt::ScreenLink;
    use quartz_rt::device::Region;
    use quartz_wire::registry::{self, Claim};

    /// Aucune carte ne peut plus écrire dans une part DMA de ce service.
    pub struct Clear(());

    impl Clear {
        /// Aucune adresse de la part n'a été écrite dans la carte : pas de
        /// carte, pas de part, identification seule, ou démarrage refusé
        /// avant de toucher la carte.
        pub const fn untouched() -> Self {
            Self(())
        }

        /// La carte a confirmé son arrêt ([`Quiet`]).
        pub const fn quiet(_: Quiet) -> Self {
            Self(())
        }
    }

    /// La part montrée à une carte qui n'a pas confirmé son arrêt : tenue
    /// (projetée, jamais fermée) tant que le service vit.
    pub struct Shown {
        /// La part ; jamais rendue avant la maîtrise du bus coupée (tenue
        /// seulement : nommée pour ne pas être lâchée).
        pub _memory: Region,
        /// La carte, pour faire couper sa maîtrise du bus.
        pub claim: Claim,
    }

    /// Ce que le départ de la carte laisse.
    pub enum Settled {
        /// Voir [`Clear`].
        Clear(Clear),
        /// Voir [`Shown`].
        Live(Shown),
    }

    /// Le départ `left` d'une carte à qui la part `memory` a été montrée.
    pub fn settle(left: Result<Quiet, Error>, memory: Region, claim: Claim) -> Settled {
        match left {
            Ok(quiet) => Settled::Clear(Clear::quiet(quiet)),
            Err(_) => Settled::Live(Shown {
                _memory: memory,
                claim,
            }),
        }
    }

    /// Fait couper la maîtrise du bus de la carte par le gestionnaire
    /// (`registry::quiesce`) : `Clear` sur un oui franc. Limite : c'est la
    /// carte qui respecte le bit et répond à sa relecture ; une carte
    /// hostile peut l'ignorer. La vraie barrière est l'IOMMU, dont Basalte
    /// détache la part à la sortie (relecture de b054d21, p2).
    ///
    /// # Errors
    ///
    /// La part, toujours montrée, et le refus.
    pub fn cut(
        link: &mut ScreenLink<'_>,
        shown: Shown,
    ) -> Result<Clear, (Shown, registry::Error<basalte_sys::Error>)> {
        match registry::quiesce(link, &shown.claim) {
            Ok(()) => Ok(Clear(())),
            Err(error) => Err((shown, error)),
        }
    }

    /// La seule sortie du service après la réclamation de la carte.
    pub fn exit(code: u64, _: Clear) -> ! {
        process_exit(code)
    }
}

use part::{Clear, Settled, Shown};

fn fail(why: &'static [u8], code: u64) -> ! {
    journal::failed(why);
    process_exit(code)
}

/// Les registres de la carte, projetés.
struct Registers {
    registers: Region,
    /// Une attente déjà refusée par le noyau, et sa raison dite.
    refused_wait: bool,
}

impl Host for Registers {
    fn read32(&mut self, offset: u32) -> u32 {
        self.registers.read32(u64::from(offset))
    }

    fn write32(&mut self, offset: u32, value: u32) {
        self.registers.write32(u64::from(offset), value);
    }

    fn pause(&mut self, microseconds: u32) -> Result<u32, Error> {
        // Activement jusqu'à 0,5 ms, en dormant au-delà : les repos de
        // 25 ms et les pas de 1 ms rendent le cœur (`quartz_rt::pause`).
        let waited =
            quartz_rt::pause(u64::from(microseconds).saturating_mul(1000)).map_err(|error| {
                // La raison du noyau, dite une fois : « a wait was refused »
                // ne dit pas qu'il manquait de la mémoire (0.39.0).
                if !self.refused_wait {
                    self.refused_wait = true;
                    journal::wait_refused(error);
                }
                Error::Clock
            })?;
        Ok(u32::try_from(waited / 1000).unwrap_or(u32::MAX))
    }
}

/// La carte et la part DMA, pour le démarrage.
struct Booting<'a> {
    registers: &'a mut Registers,
    memory: Region,
    physical: u64,
}

impl Host for Booting<'_> {
    fn read32(&mut self, offset: u32) -> u32 {
        self.registers.read32(offset)
    }

    fn write32(&mut self, offset: u32, value: u32) {
        self.registers.write32(offset, value);
    }

    fn pause(&mut self, microseconds: u32) -> Result<u32, Error> {
        self.registers.pause(microseconds)
    }
}

impl Dma for Booting<'_> {
    fn address(&self) -> u64 {
        self.physical
    }

    fn size(&self) -> usize {
        usize::try_from(self.memory.bytes()).unwrap_or(0)
    }

    fn store(&mut self, offset: usize, bytes: &[u8]) -> bool {
        self.memory.store(offset as u64, bytes)
    }

    fn load(&mut self, offset: usize, bytes: &mut [u8]) -> bool {
        self.memory.load(offset as u64, bytes)
    }
}

/// Réclame la première carte que le droit ouvre, avec `pages` pages DMA ;
/// sans carte, le service s'arrête.
fn claim(link: &mut ScreenLink<'_>, pages: u64) -> Option<Claim> {
    for rank in 0..CARDS {
        match registry::claim(link, CLASS_WIRELESS, rank, pages) {
            Ok(Some(claim)) => return Some(claim),
            Ok(None) => break,
            Err(registry::Error::Link(error)) if unanswered(error) => {
                journal::manager_unanswered(error, link.buffer.waited_ms());
                return None;
            }
            Err(_) => {}
        }
    }
    // Rien à servir et rien de tenu : le service s'arrête (code 0, « init:
    // iwl ended ») au lieu d'attendre des appels.
    journal::say(b"iwl: no AX211 card, stopping\n");
    process_exit(0)
}

/// Réclame la carte et en projette les registres, et la part DMA si
/// `pages` n'est pas nul. Le micrologiciel refusé par le noyau
/// (`entry_refused`) : une carte réclamée n'est pas touchée, et le service
/// sort en code 4.
fn bring_up(
    link: &mut ScreenLink<'_>,
    pages: u64,
    entry_refused: bool,
) -> Option<(Registers, Option<DmaPart>, Claim)> {
    let claim = claim(link, pages)?;
    let address = claim.address;
    if entry_refused {
        journal::card_untouched(address, EXIT_KERNEL);
        process_exit(EXIT_KERNEL)
    }
    let handle = match registry::take(link, &claim, What::Registers) {
        Ok(handle) => handle,
        // Un refus du noyau (table des poignées pleine, quota) se dit avec
        // sa raison, jamais comme des registres que le gestionnaire n'a
        // pas donnés (0.39.0, relecture).
        Err(registry::Error::Link(error)) => {
            journal::registers_not_taken(address, error);
            return None;
        }
        Err(_) => {
            journal::registers_not_given(address);
            return None;
        }
    };
    // Pages de registres, à part des pages DMA (`pages`) : sous un même
    // nom, elles remplaçaient la part DMA demandée par les 4 pages du BAR
    // (0.38.0, vu sur la vraie carte : « card at …, 4 DMA pages »).
    let register_pages = (claim.registers / PAGE).min(REGISTER_PAGES);
    let registers = match Region::map(
        handle,
        REGISTERS_VA,
        register_pages,
        ACCESS_READ | ACCESS_WRITE,
    ) {
        Ok(registers) => registers,
        Err(error) => {
            journal::registers_not_mapped(address, error);
            let _ = handle_close(handle);
            return None;
        }
    };
    journal::registers(address, claim.registers);
    // La part DMA : sans elle, la carte n'est qu'identifiée. Donnée mais
    // non projetée (quota trop court, par exemple) : dit avec la raison du
    // noyau, jamais comme une part refusée (0.39.0).
    let memory = if pages > 0 {
        match dma(link, &claim, pages) {
            Ok(memory) => Some(memory),
            Err(None) => {
                journal::say(b"iwl: DMA pages not given, identification only\n");
                None
            }
            Err(Some(error)) => {
                journal::dma_failed(error);
                None
            }
        }
    } else {
        None
    };
    Some((
        Registers {
            registers,
            refused_wait: false,
        },
        memory,
        claim,
    ))
}

/// Prend la part DMA de `claim`, en projette `pages` pages et donne son
/// adresse de bus. `Err(None)` : part trop petite ou pas donnée par le
/// gestionnaire ; `Err(Some(error))` : le noyau refuse l'appel qui la
/// porte (table des poignées pleine, quota) ou sa projection.
fn dma(
    link: &mut ScreenLink<'_>,
    claim: &Claim,
    pages: u64,
) -> Result<(Region, u64), Option<basalte_sys::Error>> {
    if claim.dma_pages < pages {
        return Err(None);
    }
    let handle = registry::take(link, claim, What::Dma).map_err(|error| match error {
        registry::Error::Link(error) => Some(error),
        _ => None,
    })?;
    let mapped = memory_physical(handle).and_then(|physical| {
        Region::map(handle, DMA_VA, pages, ACCESS_READ | ACCESS_WRITE)
            .map(|memory| (memory, physical))
    });
    let (memory, physical) = match mapped {
        Ok(mapped) => mapped,
        Err(error) => {
            let _ = handle_close(handle);
            return Err(Some(error));
        }
    };
    journal::dma(claim.address, pages);
    Ok((memory, physical))
}

/// Le micrologiciel vérifié et ce qui va avec : les pages DMA qu'il
/// demande, PNVM compris, et le sort du PNVM de l'image.
struct Loaded<'a> {
    ucode: Ucode<'a>,
    pages: u64,
    pnvm: PnvmPlan<'a>,
}

/// Vérifie le micrologiciel et le PNVM, et compte les pages DMA qu'ils
/// demandent.
fn firmware<'a>(file: Option<&'a [u8]>, pnvm: Option<&'a [u8]>) -> Option<Loaded<'a>> {
    let Some(file) = file else {
        journal::say(b"iwl: no firmware in the boot image\n");
        return None;
    };
    let ucode = match Ucode::parse(file) {
        Ok(ucode) => ucode,
        Err(error) => {
            journal::firmware_refused(file.len(), error);
            return None;
        }
    };
    // Le PNVM jugé avec la borne de la part : s'il la ferait passer, lui
    // seul est écarté (relecture de f4da7ed, q4).
    let (plan, pages) = boot::plan(&ucode, pnvm, registry::DMA_PAGES_MAX);
    journal::said_pnvm(pnvm.map(<[u8]>::len), plan, ucode.fragmented_pnvm);
    let pages = pages.filter(|pages| *pages <= registry::DMA_PAGES_MAX);
    journal::firmware(file.len(), &ucode, pages);
    let pages = pages?;
    Some(Loaded {
        ucode,
        pages,
        pnvm: plan,
    })
}

/// Rend la carte et le dit ; rend le départ.
fn give_back(registers: &mut Registers) -> Result<ident::Quiet, Error> {
    let left = ident::leave(registers);
    journal::said_left(left);
    left
}

/// Démarre le micrologiciel jusqu'à ALIVE, puis rend la carte.
/// Vrai si le micrologiciel s'est dit en vie (ALIVE, état bon).
/// Jusqu'où le micrologiciel est allé.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reached {
    /// Pas d'ALIVE bon (J2 manqué).
    Nothing,
    /// ALIVE bon, aucun PNVM pour le SKU de la carte : J3 pas tenté (le
    /// banc du 2026-12-24 : sans lui, la faute « PNVM data is missing »).
    NoPnvm,
    /// ALIVE bon, initialisation manquée (J3 manqué).
    Alive,
    /// Initialisé (J3).
    Initialized,
}

/// La part `memory` est montrée à la carte dès le démarrage : ce que son
/// départ laisse ([`Settled`]) est rendu avec ce que la carte a atteint.
/// La partie du PNVM pour la carte que l'ALIVE décrit, comme Linux
/// (`iwl_pnvm_load`) : aucune sans SKU ou de SKU nul (`Ok(None)`) ; sinon
/// celle du fichier de l'image, choisie par le SKU, la MAC et la radio
/// ([`Pnvm::parse`]). Aucune : dit, `Err` (J3 n'est pas tenté).
fn choose<'a>(
    registers: &mut Registers,
    alive: &Alive,
    plan: PnvmPlan<'a>,
    identity: &Identity,
) -> Result<Option<Pnvm<'a>>, ()> {
    let sku = match alive.sku_id {
        Some(sku) if sku != [0; 3] => sku,
        _ => return Ok(None),
    };
    // Choisis par le micrologiciel : écrits seulement après le filtre de
    // l'adresse (relecture de f4da7ed, q1) ; la partie se choisit sur le
    // SKU entier.
    let (said, masked) = init::said_sku(registers, sku);
    journal::said_masked(masked);
    let file = match plan {
        PnvmPlan::Kept(file, _) => file,
        PnvmPlan::Absent => {
            journal::chosen(said, Chosen::Absent);
            return Err(());
        }
        // Le refus est déjà dit avec sa raison (q2) : rappelé tel quel.
        PnvmPlan::Refused(error) => {
            journal::chosen(said, Chosen::Refused(error));
            return Err(());
        }
        PnvmPlan::SetAside(_) => {
            journal::chosen(said, Chosen::SetAside);
            return Err(());
        }
    };
    let card = pnvm::Card {
        sku,
        hw_rev: identity.hw_rev,
        rf_id: identity.hw_rf_id,
    };
    match Pnvm::parse(file, &card) {
        Ok(part) => {
            journal::chosen(said, Chosen::Part(&part));
            Ok(Some(part))
        }
        Err(error) => {
            journal::chosen(said, Chosen::Refused(error));
            Err(())
        }
    }
}

fn load(
    registers: &mut Registers,
    memory: (Region, u64),
    claim: Claim,
    loaded: &Loaded<'_>,
    identity: &Identity,
) -> (Reached, Settled) {
    let ucode = &loaded.ucode;
    let (memory, physical) = memory;
    let mut booting = Booting {
        registers,
        memory,
        physical,
    };
    let alive = match boot::start_with(&mut booting, ucode, identity.hw_rev, loaded.pnvm.reserve())
    {
        Ok(alive) => alive,
        // Le départ est déjà tenté ; il reste à le dire.
        Err(failed) => {
            journal::not_started(failed.cause);
            let settled = match failed.left {
                Some(left) => {
                    journal::said_left(left);
                    part::settle(left, booting.memory, claim)
                }
                // Refusé avant de toucher la carte.
                None => Settled::Clear(Clear::untouched()),
            };
            return (Reached::Nothing, settled);
        }
    };
    journal::report_alive(&alive);
    if !alive.ok() {
        let left = give_back(booting.registers);
        return (Reached::Nothing, part::settle(left, booting.memory, claim));
    }
    let Ok(given) = choose(booting.registers, &alive, loaded.pnvm, identity) else {
        let left = give_back(booting.registers);
        return (Reached::NoPnvm, part::settle(left, booting.memory, claim));
    };
    match init::run(&mut booting, ucode, &alive, given.as_ref()) {
        Ok(ready) => {
            journal::report_ready(&ready);
            // Le micrologiciel tourne : la poignée de main de Linux, puis
            // le départ.
            let (shaken, left) = init::stop(booting.registers);
            journal::said_handshake(shaken);
            journal::said_left(left);
            (
                Reached::Initialized,
                part::settle(left, booting.memory, claim),
            )
        }
        Err(stopped) => {
            journal::report_stopped(&stopped);
            (
                Reached::Alive,
                part::settle(stopped.left, booting.memory, claim),
            )
        }
    }
}

/// La carte n'a pas confirmé son arrêt : le gestionnaire coupe sa maîtrise
/// du bus, puis le service sort en erreur (la part rendue avec lui). S'il
/// ne la coupe pas, le service garde la part et ne sort jamais.
fn cut(link: &mut ScreenLink<'_>, endpoint: u64, shown: Shown) -> ! {
    match part::cut(link, shown) {
        Ok(clear) => {
            journal::cut(EXIT_LIVE);
            part::exit(EXIT_LIVE, clear)
        }
        Err((shown, error)) => {
            journal::not_cut(error);
            park(link.buffer, endpoint, shown)
        }
    }
}

/// Garde la part pour toujours (`_shown`, jamais rendu) : répond « en
/// panne » à tout appel, et ne sort pas, même sur une réception refusée :
/// elle se repose alors (`quartz_rt::rest` : une seconde ; sans horloge,
/// une attente sans fin ; sans elle, des cessions du cœur comptées) et
/// recommence, sans jamais tenir un cœur à vide (relecture de b054d21, p3).
fn park(buffer: &mut Buffer, endpoint: u64, _shown: Shown) -> ! {
    let mut told = false;
    loop {
        buffer.accept(0);
        match receive(endpoint, u64::MAX) {
            Ok(message) if message.info & INFO_NOTIFICATION != 0 => {}
            Ok(_) => {
                let _ = reply(
                    message_info(0, 0, frames::LABEL, false),
                    frames::status(frames::STATUS_DEVICE),
                );
            }
            Err(_) => {
                let rested = quartz_rt::rest();
                if rested != Rested::Slept && !told {
                    told = true;
                    journal::say(if rested == Rested::Forever {
                        b"iwl: receive and clock refused, parked without end\n" as &'static [u8]
                    } else {
                        b"iwl: receive, clock and wait refused, parked yielding\n"
                    });
                }
            }
        }
    }
}

/// Identifie la carte, puis démarre le micrologiciel s'il est là et lui
/// va ; rend ce que le départ de la carte laisse.
fn drive(
    mut registers: Registers,
    memory: Option<(Region, u64)>,
    claim: Claim,
    loaded: Option<Loaded<'_>>,
) -> Settled {
    // Scénario du départ non confirmé seulement : la part, à peine prise,
    // est tenue pour montrée à une carte qui ne s'est pas arrêtée.
    #[cfg(feature = "essai-depart")]
    if let Some((memory, _)) = memory {
        journal::say(b"iwl: card at departure NOT confirmed (trial)\n");
        return Settled::Live(Shown {
            _memory: memory,
            claim: trial_claim(claim),
        });
    }
    match ident::identify(&mut registers) {
        Ok(identity) => {
            journal::report(&identity);
            // La carte est rendue, puis reprise par le démarrage ; aucune
            // adresse de la part ne lui a encore été donnée.
            let _ = give_back(&mut registers);
            match (identity.firmware(), loaded, memory) {
                (Ok(_), Some(loaded), Some(memory)) => {
                    // La ligne finale suit ce que `load` a vu (0.38.0
                    // disait ALIVE même sans lui).
                    let (reached, settled) =
                        load(&mut registers, memory, claim, &loaded, &identity);
                    match reached {
                        Reached::Nothing => {
                            journal::say(b"iwl: firmware NOT loaded (J2 failed), serving none\n");
                        }
                        Reached::NoPnvm => {
                            journal::say(
                                b"iwl: firmware loaded (J2), no PNVM for this card, serving none\n",
                            );
                        }
                        Reached::Alive => {
                            journal::say(
                                b"iwl: firmware NOT initialized (J3 failed), serving none\n",
                            );
                        }
                        Reached::Initialized => {
                            journal::say(b"iwl: firmware initialized (J3), serving none\n");
                        }
                    }
                    settled
                }
                _ => {
                    journal::say(b"iwl: identification only, no firmware loaded, serving none\n");
                    Settled::Clear(Clear::untouched())
                }
            }
        }
        Err(error) => {
            journal::not_identified(error);
            Settled::Clear(Clear::untouched())
        }
    }
}

/// Scénario de la coupure refusée seulement : le gestionnaire est prié de
/// couper la maîtrise du bus d'une fonction que le pilote ne tient pas.
#[cfg(feature = "essai-depart")]
const fn trial_claim(claim: Claim) -> Claim {
    if cfg!(feature = "essai-coupure-refusee") {
        Claim {
            address: claim.address ^ 1,
            ..claim
        }
    } else {
        claim
    }
}

// Le point d'entrée que `basalte-sys` appelle doit garder son nom, et le
// tampon de messages se prend au mot de départ : ce sont les deux seuls
// `unsafe` du service.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
extern "C" fn basalte_main(word: u64, _: u64) -> ! {
    // SAFETY: `word` est le mot de départ donné par `init` à ce fil, le
    // fil initial ; aucun autre `Buffer` n'est construit.
    let Some(mut buffer) = (unsafe { Buffer::new(word) }) else {
        fail(b"no message buffer", EXIT_KERNEL)
    };
    buffer.open_log();
    let Some(block) = buffer.start_block() else {
        fail(b"start block", EXIT_KERNEL)
    };
    let manager = block
        .find(|cap| matches!(cap, Cap::Registry(..)))
        .and_then(|grant| grant.handle)
        .map(u64::from);
    let Some(manager) = manager else {
        fail(b"no registry capability", EXIT_KERNEL)
    };
    // Le micrologiciel, par la seule entrée que le manifeste donne : une
    // fenêtre en lecture seule sur ses pages, de sa longueur exacte, jamais
    // copiée. Entrée absente ou vide : pas de micrologiciel. Présente mais
    // non projetée (quota trop court, par exemple) : un échec, dit, jamais
    // « pas de micrologiciel » ; la sortie attend la réclamation : sans
    // carte, l'arrêt propre (code 0) ; avec une carte, code 4, la carte
    // laissée intacte. La part DMA à réclamer se compte sur le fichier :
    // il faut le projeter avant de réclamer.
    let (image, entry_refused) = match Sealed::map_entry(block.entry(FIRMWARE_ENTRY), IMAGE_VA) {
        Ok(image) => (image, false),
        Err(refused) => {
            journal::entry_refused(FIRMWARE_ENTRY, refused);
            (None, true)
        }
    };
    // Le PNVM, par sa propre entrée, comme le micrologiciel. Refusé : dit,
    // et compté comme absent (J3 n'est alors pas tenté sur une carte dont
    // le SKU en demande un).
    let pnvm_image = match Sealed::map_entry(block.entry(PNVM_ENTRY), PNVM_VA) {
        Ok(mapped) => mapped,
        Err(refused) => {
            journal::entry_refused(PNVM_ENTRY, refused);
            None
        }
    };
    let loaded = if entry_refused {
        None
    } else {
        firmware(
            image.as_ref().map(Sealed::bytes),
            pnvm_image.as_ref().map(Sealed::bytes),
        )
    };
    let Some(endpoint) = block.handle(Cap::Receive).map(u64::from) else {
        fail(b"no receive capability", EXIT_KERNEL)
    };
    let pages = loaded.as_ref().map_or(0, |loaded| loaded.pages);
    let mut link = ScreenLink {
        endpoint: manager,
        buffer: &mut buffer,
        timeout: Some(REGISTRY_TIMEOUT_NS),
    };
    let card = bring_up(&mut link, pages, entry_refused);
    let settled = match card {
        Some((registers, memory, claim)) => drive(registers, memory, claim, loaded),
        None => Settled::Clear(Clear::untouched()),
    };
    let clear: Clear = match settled {
        Settled::Clear(clear) => clear,
        Settled::Live(shown) => cut(&mut link, endpoint, shown),
    };
    // Seulement ici, aucune carte ne pouvant plus écrire dans la part, le
    // service peut sortir sur une panne de réception.
    loop {
        // Aucune poignée n'est acceptée : rien n'est encore servi.
        buffer.accept(0);
        let message = match receive(endpoint, u64::MAX) {
            Ok(message) if message.info & INFO_NOTIFICATION != 0 => continue,
            Ok(message) => message,
            Err(_) => {
                journal::say(b"iwl: FAILED receive\n");
                part::exit(EXIT_KERNEL, clear)
            }
        };
        let _ = message.label;
        // Un appelant mort entre-temps n'attend plus de réponse.
        let _ = reply(
            message_info(0, 0, frames::LABEL, false),
            frames::status(frames::STATUS_DEVICE),
        );
    }
}
