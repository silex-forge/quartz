//! Pilote virtio-gpu 2D de Quartz, service de Basalte : la carte montre
//! l'image que le compositeur compose, et tient le curseur
//! (`quartz_wire::gpu`).
//!
//! ```text
//! caps = [receive, registry:0x038000, log]
//! caps = [receive, registry:0x038000, log, endpoint:<moteur de rendu>]
//! ```
//!
//! Il ne tient aucune racine du matériel. Il réclame au gestionnaire de
//! périphériques (le droit du manifeste est cette classe exacte) la
//! première fonction d'affichage `03.80.00` qui est virtio
//! moderne, en reçoit le BAR de ses structures, [`PAGES`] pages de
//! l'arène DMA (les deux anneaux, les cases des commandes, la liste des
//! pages des ressources) et, si la fonction a MSI-X, son interruption.
//!
//! **Interruption** (0.36.0) : le vecteur 0 annonce les retours de la file
//! de contrôle et les changements de la configuration. Un second fil
//! l'attend et réveille le fil principal (module `irq`) : pendant un lot,
//! celui-ci dort jusqu'au retour, et au repos il ne se réveille que pour un
//! appel ou un changement de définition, jamais à échéance. Sans MSI-X, la
//! file est relue (20 µs entre deux lectures) et la configuration toutes
//! les 100 ms, comme avant.
//!
//! **L'image de balayage** est une mémoire anonyme du pilote (payée par
//! son quota), prêtée en lecture seule au gestionnaire, qui l'épingle et
//! l'ouvre à la seule carte dans l'IOMMU (`quartz_wire::registry::pin`) :
//! la carte en reçoit les pages, éparses, regroupées en suites. Le
//! compositeur en reçoit une poignée qui ne permet que lire, écrire et
//! projeter ; il compose, puis présente ses zones abîmées.
//!
//! **Double tampon** (0.36.0, `quartz_virtio_gpu::flip`) : deux ressources
//! de l'hôte sur ces mêmes pages. Une présentation ne copie que dans la
//! cachée (ses zones et celles qu'elle a manquées), puis la montre et
//! l'affiche, le lot fini sur une barrière (`FLAG_FENCE`) dont la réponse
//! est attendue avant de répondre au compositeur : la sortie passe d'une
//! image entière à la suivante, sans déchirure. Le rendu reste sur
//! processeur : opaque, sans effet.
//!
//! **Le curseur** est une ressource de 64 × 64 pixels, son image une
//! seconde mémoire épinglée par le gestionnaire ; la file du curseur le
//! forme et le déplace, sans toucher l'image de balayage.
//!
//! **Changement de définition** : la carte lève un événement (fenêtre de
//! l'hôte redimensionnée) ; le pilote relit les définitions, fait une
//! nouvelle image, la montre, défait l'ancienne, et la génération avance :
//! le compositeur reprend l'image.
//!
//! **Accélération** (`quartz_wire::accel`) : quand la carte l'offre et que
//! le gestionnaire confie la fenêtre de l'hôte, le pilote sert au moteur
//! de rendu un contexte de l'hôte, des soumissions et des blobs. Le moteur
//! de rendu est celui que le manifeste du pilote nomme (`endpoint:<nom>`,
//! dont le pilote ne retient que l'étiquette) : lui seul parle ce
//! protocole, et l'écran lui est refusé ; sans lui, personne. Aucune
//! commande accélérée n'est attendue : une seule est en vol, sa réponse
//! est reprise entre les appels, et son délai passé ne coûte que la
//! session (`quartz_wire::accel::Server`), jamais l'écran. Le pilote ne
//! lit pas ce qu'il soumet : la frontière est le contexte de l'hôte.
//!
//! Sans carte il reste en vie et répond « pas de carte ». Une carte qui
//! ment ou ne répond plus finit le processus : son superviseur le relance,
//! la carte est remise à zéro, le compositeur reprend l'image.
#![no_std]
#![no_main]

use core::sync::atomic::{Ordering, fence};

use basalte_manifest::Cap;
use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, Error as SysError, INFO_NOTIFICATION, ObjectType, Rights, clock_now,
    handle_close, handle_duplicate, handle_info, memory_create, memory_derive, memory_physical,
    memory_pin, memory_pin_page, message_info, process_exit, receive, reply, spin_delay,
};
use quartz_rt::block::peer_gone;
use quartz_rt::device::{Lasting, PAGE, Region};
use quartz_rt::virtio::{Dma, Mmio, Slot, enable, located, reset};
use quartz_rt::{
    Buffer, HardwareText, Line, REGISTRY_TIMEOUT_NS, Say, ScreenLink, place, rights, say,
    unanswered, unanswered_line,
};
use quartz_virtio::RingMemory;
use quartz_virtio::features::EVENT_IDX;
use quartz_virtio::transport::{NO_VECTOR, Registers, Transport};
use quartz_virtio_gpu::blit::{COPIES_BYTES, TYPED_BYTES};
use quartz_virtio_gpu::command::{self, Command, ENTRY_BYTES, Reply};
use quartz_virtio_gpu::control::{Control, Cursor, Finished};
use quartz_virtio_gpu::display::{CONFIG_BYTES, Config, EVENTS_CLEAR, Mode};
use quartz_virtio_gpu::flip::Flip;
use quartz_virtio_gpu::scanout::{CURSOR_SIDE, Runs};
use quartz_virtio_gpu::stage::{Broken, Lots, Names, Picture, Prepared, Stage};
use quartz_virtio_gpu::{FEATURE_EDID, accel};
use quartz_wire::accel::{self as wire_accel, Ahead, Offer, Silence};
use quartz_wire::gpu::{self, Action, CAP_CURSOR, CAP_SCANOUT, Server};
use quartz_wire::registry::{self, Claim, Granted, Interrupt, VirtioLayout, What};
use quartz_wire::{Call, Words};

/// Classe, sous-classe et interface d'un affichage « autre » : celle de
/// virtio-gpu.
const CLASS_DISPLAY_OTHER: u32 = 0x03_80_00;
/// Fonctions examinées, au plus.
const CARDS: u64 = 4;
/// Descripteurs de la file de contrôle, de celle du curseur.
const CONTROL: usize = 64;
const CURSOR: usize = 16;
/// Pages DMA : un anneau par page, les cases des commandes, celles du
/// curseur, la liste des pages d'une ressource.
const CONTROL_RING_PAGE: u64 = 0;
const CURSOR_RING_PAGE: u64 = 1;
const SLOTS_PAGE: u64 = 2;
const SLOTS_PAGES: u64 = 11;
const CURSOR_AREA_PAGE: u64 = SLOTS_PAGE + SLOTS_PAGES;
const ENTRIES_PAGE: u64 = CURSOR_AREA_PAGE + 1;
const ENTRIES_PAGES: u64 = 32;
/// La page des octets d'une soumission : à l'accélération seule (la zone
/// des listes sert aux lots du 2D pendant qu'une soumission est en vol).
const SUBMIT_PAGE: u64 = ENTRIES_PAGE + ENTRIES_PAGES;
/// La page des octets que le pilote soumet lui-même, à son contexte de
/// copie, dans un lot de l'écran.
const COPY_PAGE: u64 = SUBMIT_PAGE + 1;
const _: () = assert!(COPIES_BYTES as u64 <= PAGE && TYPED_BYTES as u64 <= PAGE);
/// Les pages noires de l'image neutre : quelques-unes, d'un seul tenant,
/// répétées d'un bout à l'autre de l'image. Lues par la carte seule, et
/// jamais réécrites.
const BLANK_PAGE: u64 = COPY_PAGE + 1;
const BLANK_PAGES: u64 = 4;
/// Pages de l'arène DMA demandées.
const PAGES: u64 = BLANK_PAGE + BLANK_PAGES;
/// Entrées d'une liste de pages, au plus.
const MAX_ENTRIES: u64 = ENTRIES_PAGES * PAGE / ENTRY_BYTES as u64;
/// Octets d'une entrée, en `u32`.
const ENTRY_BYTES_U32: u32 = 16;
const _: () = assert!(ENTRY_BYTES_U32 as usize == ENTRY_BYTES);
/// Le contexte de rendu du client de l'accélération : un seul.
const CONTEXT: u32 = 1;
/// Le contexte de copie du pilote : lui seul y soumet.
const COPY_CONTEXT: u32 = 2;
/// Sa ligne de temps du processeur : une barrière y passe quand le fil du
/// contexte a exécuté ce qui la précède.
const CONTEXT_TIMELINE: u8 = 0;
/// Ressources : les deux de l'image de balayage (double tampon, sur les
/// mêmes pages), le curseur, l'image neutre.
const SCANOUT_ID: u32 = 1;
const CURSOR_ID: u32 = 2;
const BACK_ID: u32 = 3;
const NEUTRAL_ID: u32 = 4;
/// Rangs des épingles faites par le gestionnaire : l'image, le curseur.
const RANK_SCANOUT: u64 = 0;
const RANK_CURSOR: u64 = 1;
/// Le vecteur MSI-X (la première entrée de la table, que le gestionnaire
/// programme) : retours de la file de contrôle et changements de la
/// configuration.
const VECTOR: u16 = 0;
/// La sortie montrée.
const SCANOUT: u32 = 0;
/// Adresses des projections : registres, pages DMA.
const REGISTERS_VA: u64 = 372 << 30;
const DMA_VA: u64 = REGISTERS_VA + (512 << 20);
/// Où un témoin de vie est projeté, le temps de le juger.
const WITNESS_VA: u64 = 375 << 30;
/// Pages des registres projetées, au plus.
const REGISTER_PAGES: u64 = 16;
/// Délai d'une commande accélérée : au-delà, sa session est fermée, et
/// rien d'autre. Au plus l'attente d'un lot de l'écran
/// ([`wire_accel::BATCH_NS`]).
const ACCEL_NS: u64 = 1_000_000_000;
/// Sans interruption, délai entre deux relectures de la file tant qu'une
/// commande accélérée est en vol.
const ACCEL_POLL_NS: u64 = 1_000_000;
/// Délai entre deux regards au témoin de vie du moteur de rendu.
const SWEEP_NS: u64 = 1_000_000_000;
/// Pause entre deux relectures de la file, sans interruption.
const POLL_NS: u64 = 20_000;
/// Intervalle de la relecture des événements de la carte, sans
/// interruption.
const EVENTS_NS: u64 = 100_000_000;
/// Code de sortie : carte cassée (le superviseur relance).
const EXIT_CARD: u64 = 2;
/// Code de sortie : appel au noyau refusé.
const EXIT_KERNEL: u64 = 4;

fn fail(why: &'static [u8], code: u64) -> ! {
    say(b"gpu: FAILED ");
    say(why);
    say(b"\n");
    process_exit(code)
}

/// Une carte lente, pour le scénario `gpu-lent` : le premier capset et
/// les soumissions dont le deuxième mot est [`LATE`](slow::LATE) ne partent
/// vers la carte qu'après [`DELAY_NS`](slow::DELAY_NS), celles dont c'est
/// [`NEVER`](slow::NEVER) ne partent jamais. Pour la session, c'est une
/// commande partie dont la réponse tarde ou ne vient pas.
#[cfg(feature = "essai-lent")]
mod slow {
    /// Marque lue dans l'image de démarrage : cette construction n'est pas
    /// livrable.
    #[used]
    static TEST_BUILD: [u8; 34] = *b"QUARTZ-TEST-BUILD: gpu essai-lent\n";

    /// « LATE », « NEVR » en petit-boutiste.
    pub const LATE: u32 = 0x4554_414C;
    pub const NEVER: u32 = 0x5256_454E;
    /// Trois secondes : trois fois le délai d'une commande accélérée.
    pub const DELAY_NS: u64 = 3_000_000_000;
    /// Une commande retenue : elle, sa charge (adresse, octets), et quand
    /// la lâcher.
    pub type Held = (quartz_virtio_gpu::accel::Command, Option<(u64, u32)>, u64);
}

/// Des soumissions sans barrière, pour le scénario `gpu-opale-retenu` : la
/// carte répond avant de les avoir exécutées, et la création suivante
/// retient sa file de contrôle.
#[cfg(feature = "essai-echange")]
mod exchanged {
    /// Marque lue dans l'image de démarrage : cette construction n'est pas
    /// livrable.
    #[used]
    static TEST_BUILD: [u8; 37] = *b"QUARTZ-TEST-BUILD: gpu essai-echange\n";
}

#[cfg(feature = "essai-sans-barriere")]
mod unfenced {
    /// Marque lue dans l'image de démarrage : cette construction n'est pas
    /// livrable.
    #[used]
    static TEST_BUILD: [u8; 43] = *b"QUARTZ-TEST-BUILD: gpu essai-sans-barriere\n";
}

#[cfg(feature = "essai-mort")]
mod death {
    //! Mort sur commande, pour le scénario de relance.

    /// Marque lue dans l'image de démarrage : cette construction n'est pas
    /// livrable.
    #[used]
    static TEST_BUILD: [u8; 34] = *b"QUARTZ-TEST-BUILD: gpu essai-mort\n";

    /// Code de sortie de la mort voulue.
    const EXIT_KILLED: u64 = 7;

    /// Au premier lancement, meurt à la deuxième présentation, sans
    /// répondre : le compositeur la voit échouer.
    pub struct Death {
        pub restarted: bool,
        pub presents: u32,
    }

    impl Death {
        pub fn check(&mut self, call: &quartz_wire::Call) {
            if call.words[0] != quartz_wire::gpu::OP_PRESENT {
                return;
            }
            self.presents = self.presents.saturating_add(1);
            if !self.restarted && self.presents == 2 {
                super::fail(b"killed by the scenario", EXIT_KILLED);
            }
        }
    }
}

/// Les réveils du pilote, comptés par cause : la mesure du repos
/// (`essai-reveils`, scénario `gpu-repos`). Sans la fonctionnalité, rien
/// n'est compté ni dit.
mod wakes {
    #[cfg(feature = "essai-reveils")]
    mod counted {
        use core::sync::atomic::{AtomicU64, Ordering};

        use quartz_rt::{Line, Say};

        /// Marque lue dans l'image de démarrage : cette construction n'est
        /// pas livrable.
        #[used]
        static TEST_BUILD: [u8; 37] = *b"QUARTZ-TEST-BUILD: gpu essai-reveils\n";

        /// Durée d'une fenêtre de mesure : dix secondes.
        pub const WINDOW_NS: u64 = 10_000_000_000;

        /// Appels reçus, échéances, interruptions, relectures de la file,
        /// sommeils dans l'attente d'un lot, et ceux qui ont fini à
        /// l'échéance du lot (aucune interruption ne les a réveillés).
        pub static COUNTS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

        /// Dit la fenêtre écoulée et la remet à zéro.
        pub fn report() {
            let take = |index: usize| {
                COUNTS
                    .get(index)
                    .map_or(0, |n| n.swap(0, Ordering::Relaxed))
            };
            Line::new()
                .text(b"gpu: in ")
                .decimal(WINDOW_NS / 1_000_000)
                .text(b" ms, ")
                .decimal(take(0))
                .text(b" calls, ")
                .decimal(take(1))
                .text(b" timer wakeups, ")
                .decimal(take(2))
                .text(b" interrupts, ")
                .decimal(take(3))
                .text(b" polls, ")
                .decimal(take(4))
                .text(b" sleeps, ")
                .decimal(take(5))
                .text(b" late")
                .say();
        }
    }

    #[cfg(feature = "essai-reveils")]
    pub use counted::{WINDOW_NS, report};

    /// Une cause de réveil.
    #[derive(Clone, Copy)]
    pub enum Wake {
        Call = 0,
        Timer = 1,
        Interrupt = 2,
        Poll = 3,
        Sleep = 4,
        Late = 5,
    }

    /// Compte un réveil.
    #[inline]
    pub fn count(wake: Wake) {
        #[cfg(feature = "essai-reveils")]
        if let Some(counter) = counted::COUNTS.get(wake as usize) {
            counter.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        }
        #[cfg(not(feature = "essai-reveils"))]
        let _ = wake;
    }
}

use wakes::{Wake, count};

/// Les interruptions de la carte (MSI-X), reçues par un second fil.
///
/// Une notification liée au point d'appel ne s'attend que par `receive`,
/// et un second `receive` pendant un appel tenu le libère (Basalte) : le
/// fil principal ne peut donc pas attendre la fin d'un lot sur son point
/// d'appel. Le second fil attend l'interruption sur une notification à
/// lui, avance une séquence (un mot en mémoire du processus), réveille
/// par le futex le fil principal qui dort sur elle pendant un lot, lève
/// la sonnette ([`Doorbell`]) et, hors d'un lot seulement, la
/// notification du point d'appel (au repos, un changement de définition
/// réveille le fil principal ; les retours d'un lot ne le réveillent pas
/// une fois de plus, relecture de la 0.36.0, m1), puis acquitte le
/// vecteur. Acquitter après avoir réveillé ne perd rien : une
/// interruption reçue avant l'acquittement met la porte du vecteur « en
/// attente », et l'acquittement la signale aussitôt (Basalte,
/// `basalte_msg::Gates::ack`, `GATE_PENDING`). Aucun
/// tampon de messages : ce fil ne dit rien. Le tremplin d'entrée est le
/// seul `unsafe` du service hors de son point d'entrée.
#[allow(unsafe_code)]
mod irq {
    use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

    use basalte_sys::{
        Error, INIT_SELF, THREAD_SPEC_VERSION, ThreadSpec, futex_wait, futex_wake, interrupt_ack,
        interrupt_bind, memory_create, notification_bind, notification_create, notify,
        process_exit, thread_create, wait,
    };
    use quartz_rt::device::{PAGE, Region};
    use quartz_virtio_gpu::doorbell::Doorbell;

    /// La sonnette : un lot en cours, une interruption pas encore vue.
    static DOORBELL: Doorbell = Doorbell::new();

    /// Où la pile du second fil est projetée, et ses pages.
    const STACK_VA: u64 = 373 << 30;
    const STACK_PAGES: u64 = 4;
    /// Code de sortie : le noyau refuse l'attente de l'interruption.
    const EXIT_IRQ: u64 = 4;

    /// Interruptions reçues : la séquence sur laquelle dort le fil
    /// principal.
    static SEQUENCE: AtomicU32 = AtomicU32::new(0);
    /// Le vecteur, la notification qu'il lève, celle du point d'appel.
    static VECTOR: AtomicU64 = AtomicU64::new(0);
    static RAISED: AtomicU64 = AtomicU64::new(0);
    static ENDPOINT: AtomicU64 = AtomicU64::new(0);

    // Tremplin d'entrée du fil : le noyau pose la pile alignée sur 16, une
    // fonction `extern "C"` l'attend décalée de 8, comme après un `call`
    // (le `thread_entry!` de Basalte 0.33.1, pas encore épinglé).
    // SAFETY: deux instructions, aucune pile lue ni registre supposé :
    // `irq_main` ne rend jamais la main, `ud2` n'est jamais atteint.
    core::arch::global_asm!(
        ".globl quartz_gpud_irq_entry",
        "quartz_gpud_irq_entry:",
        "call {main}",
        "ud2",
        main = sym irq_main,
    );
    // SAFETY: le symbole est le tremplin ci-dessus ; il n'est jamais
    // appelé, seulement donné au noyau comme entrée du fil.
    unsafe extern "C" {
        fn quartz_gpud_irq_entry();
    }

    extern "C" fn irq_main(_: u64) -> ! {
        let raised = RAISED.load(Ordering::Acquire);
        let endpoint = ENDPOINT.load(Ordering::Acquire);
        let vector = VECTOR.load(Ordering::Acquire);
        loop {
            if wait(raised, u64::MAX).is_err() {
                process_exit(EXIT_IRQ);
            }
            SEQUENCE.fetch_add(1, Ordering::Release);
            let _ = futex_wake(&SEQUENCE, 1);
            if DOORBELL.rung() {
                let _ = notify(endpoint, 1);
            }
            let _ = interrupt_ack(vector);
        }
    }

    /// Lie le vecteur `vector` et lance le second fil ; `endpoint` est le
    /// point d'appel du pilote. Faux si le noyau refuse : le pilote relit
    /// alors la file.
    pub fn start(vector: u64, endpoint: u64) -> bool {
        let started = || -> Result<(), Error> {
            let raised = notification_create()?;
            interrupt_bind(vector, raised, 1)?;
            let woken = notification_create()?;
            notification_bind(woken, endpoint)?;
            let stack = memory_create(STACK_PAGES)?;
            Region::map(
                stack,
                STACK_VA,
                STACK_PAGES,
                basalte_sys::ACCESS_READ | basalte_sys::ACCESS_WRITE,
            )?;
            VECTOR.store(vector, Ordering::Release);
            RAISED.store(raised, Ordering::Release);
            ENDPOINT.store(woken, Ordering::Release);
            let spec = ThreadSpec {
                version: THREAD_SPEC_VERSION,
                entry: quartz_gpud_irq_entry as *const () as u64,
                stack: STACK_VA + STACK_PAGES * PAGE,
                arg: 0,
                ..ThreadSpec::default()
            };
            thread_create(u64::from(INIT_SELF), &spec).map(|_| ())
        };
        started().is_ok()
    }

    /// Un lot commence : ses retours ne réveillent plus le fil principal.
    pub fn begin() {
        DOORBELL.begin();
    }

    /// Le lot est fini.
    pub fn end() {
        DOORBELL.end();
    }

    /// Vrai si une interruption est arrivée depuis la dernière fois (après
    /// [`end`]) : la configuration est à relire.
    pub fn take() -> bool {
        DOORBELL.take()
    }

    /// Avant de dormir : relit de même si une interruption a sonné pendant un
    /// lot fait hors d'un appel ; rien si rien n'a sonné.
    pub fn relieve(follow: impl FnMut()) -> Option<bool> {
        DOORBELL.relieve(FOLLOW_ROUNDS, follow)
    }

    /// Relit la configuration par `follow`, et encore tant qu'une
    /// interruption a sonné pendant ses lots, au plus
    /// [`FOLLOW_ROUNDS`] fois (relecture du correctif, D1).
    pub fn settle(follow: impl FnMut()) -> bool {
        DOORBELL.settle(FOLLOW_ROUNDS, follow)
    }

    /// Relectures de suite, au plus : chacune qui trouve une nouvelle
    /// définition refait l'image ; au-delà, une tempête de changements est
    /// laissée à l'appel suivant.
    const FOLLOW_ROUNDS: u32 = 8;

    /// La séquence, à lire **avant** de relire la file.
    pub fn seen() -> u32 {
        SEQUENCE.load(Ordering::Acquire)
    }

    /// Dort jusqu'à une interruption arrivée après `seen`, ou l'échéance :
    /// faux si l'échéance est passée sans interruption.
    pub fn sleep(seen: u32, deadline: u64) -> Result<bool, Error> {
        match futex_wait(&SEQUENCE, seen, deadline) {
            Ok(()) | Err(Error::WouldBlock) => Ok(true),
            Err(Error::TimedOut) => Ok(false),
            Err(error) => Err(error),
        }
    }
}

/// La reprise des mémoires confiées ([`Recall`]) : le fil qui appelle
/// `memory_revoke`, que ses clients peuvent rendre long, pour que le fil
/// principal serve l'écran pendant ce temps. Il ne dit rien et n'a pas de
/// tampon de messages ; le fil principal vient chercher l'issue.
#[allow(unsafe_code)]
mod recall {
    #[cfg(not(feature = "essai-sans-reprise"))]
    use basalte_sys::memory_revoke;
    use basalte_sys::{
        Error, INIT_SELF, THREAD_SPEC_VERSION, ThreadSpec, futex_wait, futex_wake, memory_create,
        process_exit, thread_create, thread_entry,
    };
    use quartz_rt::device::{PAGE, Region};
    use quartz_virtio_gpu::recall::Recall;

    /// Marque lue dans l'image de démarrage : cette construction n'est pas
    /// livrable.
    #[cfg(feature = "essai-sans-reprise")]
    #[used]
    static TEST_BUILD: [u8; 42] = *b"QUARTZ-TEST-BUILD: gpu essai-sans-reprise\n";

    static RECALL: Recall = Recall::new();

    /// Où la pile du fil est projetée, et ses pages.
    const STACK_VA: u64 = 374 << 30;
    const STACK_PAGES: u64 = 4;
    /// Code de sortie : le noyau refuse l'attente d'une demande.
    const EXIT_RECALL: u64 = 5;

    // SAFETY: le tremplin de Basalte : il appelle `recall_main`, qui ne rend
    // jamais la main ; le symbole n'est que donné au noyau.
    thread_entry!(quartz_gpud_recall_entry => recall_main);

    extern "C" fn recall_main(_: u64) -> ! {
        loop {
            match RECALL.asked() {
                Ok(handle) => RECALL.finish(revoke(handle)),
                Err(seen) => match futex_wait(RECALL.word(), seen, u64::MAX) {
                    Ok(()) | Err(Error::WouldBlock) => {}
                    Err(_) => process_exit(EXIT_RECALL),
                },
            }
        }
    }

    /// Reprend la mémoire `handle`. Le noyau refait lui-même l'appel, passe
    /// après passe : il ne rend la main que fini. « Poignée morte » veut dire
    /// « déjà repris » : c'est celle de l'auteur, que lui seul tient.
    #[cfg(not(feature = "essai-sans-reprise"))]
    fn revoke(handle: u64) -> bool {
        matches!(memory_revoke(handle), Ok(()) | Err(Error::InvalidHandle))
    }

    /// Contre-essai : rien n'est repris, et c'est dit fait.
    #[cfg(feature = "essai-sans-reprise")]
    fn revoke(_: u64) -> bool {
        true
    }

    /// Lance le fil. Faux si le noyau refuse.
    pub fn start() -> bool {
        let started = || -> Result<(), Error> {
            let access = basalte_sys::ACCESS_READ | basalte_sys::ACCESS_WRITE;
            Region::map(memory_create(STACK_PAGES)?, STACK_VA, STACK_PAGES, access)?;
            let spec = ThreadSpec {
                version: THREAD_SPEC_VERSION,
                entry: quartz_gpud_recall_entry as *const () as u64,
                stack: STACK_VA + STACK_PAGES * PAGE,
                ..ThreadSpec::default()
            };
            thread_create(u64::from(INIT_SELF), &spec).map(|_| ())
        };
        started().is_ok()
    }

    /// Demande la reprise de `handle`. Faux si une autre est en cours.
    pub fn ask(handle: u64) -> bool {
        let asked = RECALL.ask(handle);
        if asked {
            let _ = futex_wake(RECALL.word(), 1);
        }
        asked
    }

    /// L'issue, si elle est venue.
    pub fn take() -> Option<bool> {
        RECALL.take()
    }
}

/// Une mémoire anonyme épinglée pour la carte : l'image de balayage ou
/// celle du curseur.
struct Pinned {
    memory: u64,
    pin: u64,
}

impl Pinned {
    fn release(self) {
        let _ = handle_close(self.pin);
        let _ = handle_close(self.memory);
    }
}

/// La carte en service.
struct Card {
    transport: Transport,
    common: Mmio,
    notify: Mmio,
    device: Mmio,
    control: Control<CONTROL>,
    control_ring: Dma,
    slots: Dma,
    control_notify: u32,
    cursor: Cursor<CURSOR>,
    cursor_ring: Dma,
    cursor_area: Dma,
    cursor_notify: u32,
    entries: Dma,
    entries_address: u64,
    /// La part de l'arène : l'autorité des épingles du pilote.
    dma: u64,
    /// Le point d'appel vers le gestionnaire, qui épingle aussi les images
    /// pour la fonction réclamée (IOMMU).
    manager: u64,
    claim: Claim,
    /// Vrai si les retours de la file arrivent par interruption (MSI-X,
    /// second fil) ; sinon la file est relue.
    interrupts: bool,
    fence: u64,
    /// La fenêtre de l'hôte (poignée et octets), quand la carte offre
    /// l'accélération entière et que le gestionnaire a confié la fenêtre :
    /// le pilote en dérivera un blob à la fois. Jamais projetée ici.
    window: Option<Granted>,
    /// Capsets que la carte annonce ; 0 sans fenêtre : pas d'accélération.
    capsets: u32,
    /// Les octets du capset de Venus, tels que la carte les donne : le
    /// pilote ne les lit pas (c'est le moteur de rendu qui les jugera).
    capset: [u8; accel::MAX_CAPSET_BYTES as usize],
    /// La page des octets d'une soumission, et son adresse pour la carte.
    submit: Dma,
    submit_address: u64,
    /// La page des octets soumis au contexte de copie.
    copy: Dma,
    copy_address: u64,
    /// L'adresse des pages noires.
    blank_address: u64,
    /// Vrai tant qu'une commande accélérée est dans la file : une seule à
    /// la fois, que les lots du 2D n'attendent pas.
    flying: bool,
    /// L'échéance de la commande accélérée partie.
    deadline: u64,
    /// Un lot du 2D a trop attendu derrière elle : sa session est de trop.
    overran: bool,
    /// Sa réponse, reprise pendant un lot du 2D ou entre deux appels, pas
    /// encore dite à la session.
    landed: Option<wire_accel::Answer>,
    /// Une commande retenue pour l'essai, et quand la lâcher.
    #[cfg(feature = "essai-lent")]
    held: Option<slow::Held>,
    /// Deuxième mot de la dernière soumission, et capset déjà retenu.
    #[cfg(feature = "essai-lent")]
    mark: u32,
    #[cfg(feature = "essai-lent")]
    slowed: bool,
}

/// Pourquoi un lot n'est pas fait.
enum Fault {
    /// La carte a refusé une commande : elle reste saine.
    Refused,
    /// La carte ment ou ne répond plus.
    Broken,
}

impl Card {
    fn notify(notify: &mut Mmio, offset: u32, queue: u16) {
        fence(Ordering::SeqCst);
        notify.write16(offset, queue);
    }

    fn kick(&mut self) -> Result<(), Fault> {
        match self.control.needs_notification(&mut self.control_ring) {
            Ok(true) => Self::notify(&mut self.notify, self.control_notify, 0),
            Ok(false) => {}
            Err(_) => return Err(Fault::Broken),
        }
        Ok(())
    }

    /// Attend toutes les commandes du 2D en vol ; rend la dernière réponse
    /// d'information rencontrée. La commande accélérée en vol, s'il y en
    /// a une, n'est pas attendue : sa réponse est rangée si elle passe. Elle
    /// peut pourtant retenir la file chez l'hôte : le lot attend alors plus
    /// longtemps, et sa session le paiera ([`wire_accel::silence`]).
    fn drain(&mut self, info: &mut Option<Reply>) -> Result<(), Fault> {
        let start = clock_now(0).map_err(|_| Fault::Broken)?;
        // Au début du lot : si elle passe pendant lui, le lot est encore
        // derrière elle.
        let behind = self.flying;
        let mut refused = false;
        while self.control.in_flight() > u32::from(self.flying) {
            // La séquence avant la relecture : une interruption qui arrive
            // entre les deux réveille aussitôt.
            let seen = irq::seen();
            fence(Ordering::SeqCst);
            match self
                .control
                .complete_any(&mut self.control_ring, &self.slots, &mut self.capset)
            {
                Ok(Some(Finished::Flat(done))) => match done.outcome {
                    Ok(Reply::NoData) => {}
                    Ok(other) => *info = Some(other),
                    Err(_) => refused = true,
                },
                Ok(Some(Finished::Accel { outcome, .. })) => self.land(outcome),
                Ok(None) => self.idle(seen, start, behind)?,
                Err(_) => return Err(Fault::Broken),
            }
        }
        if refused { Err(Fault::Refused) } else { Ok(()) }
    }

    /// Range la réponse de la commande accélérée, pour la session.
    fn land<E>(&mut self, outcome: Result<accel::Reply, E>) {
        self.flying = false;
        self.landed = Some(match outcome {
            Ok(accel::Reply::NoData) => wire_accel::Answer::Done,
            Ok(accel::Reply::CapsetInfo(info)) => wire_accel::Answer::Info {
                id: info.id,
                version: info.max_version,
                bytes: info.max_size,
            },
            Ok(accel::Reply::Capset { bytes }) => wire_accel::Answer::Capset { bytes },
            Ok(accel::Reply::MapInfo(info)) => wire_accel::Answer::Mapped { info: info.0 },
            Err(_) => wire_accel::Answer::Refused,
        });
    }

    /// Relit la file sans attendre : la réponse de la commande accélérée
    /// en vol, si elle est venue. Hors d'un lot, rien du 2D n'est en vol.
    fn poll(&mut self) -> Result<(), Fault> {
        if !self.flying {
            return Ok(());
        }
        fence(Ordering::SeqCst);
        match self
            .control
            .complete_any(&mut self.control_ring, &self.slots, &mut self.capset)
        {
            Ok(Some(Finished::Accel { outcome, .. })) => {
                self.land(outcome);
                Ok(())
            }
            Ok(None) => Ok(()),
            Ok(Some(Finished::Flat(_))) | Err(_) => Err(Fault::Broken),
        }
    }

    /// Met dans la file la commande de `step`, sans l'attendre.
    fn send(&mut self, step: wire_accel::Step, now: u64) -> Result<(), Fault> {
        use wire_accel::Step;
        let context = CONTEXT;
        let command = match step {
            Step::CapsetInfo { index } => accel::Command::CapsetInfo { index },
            Step::Capset { version, bytes } => accel::Command::Capset {
                id: accel::CAPSET_VENUS,
                version,
                bytes,
            },
            Step::ContextCreate => accel::Command::ContextCreate {
                context,
                capset: accel::CAPSET_VENUS,
            },
            Step::ContextDestroy => accel::Command::ContextDestroy { context },
            Step::Create {
                resource,
                blob,
                bytes,
            } => accel::Command::CreateBlob {
                context,
                resource,
                memory: accel::BLOB_MEM_HOST3D,
                flags: accel::BLOB_FLAG_MAPPABLE,
                blob,
                size: bytes,
            },
            Step::Attach { resource } => accel::Command::ContextAttach { context, resource },
            Step::Map { resource, offset } => accel::Command::MapBlob { resource, offset },
            // Le noyau la fait, pas la carte ([`recall`]).
            Step::Revoke { .. } => return Err(Fault::Broken),
            Step::Unmap { resource } => accel::Command::UnmapBlob { resource },
            Step::Detach { resource } => accel::Command::ContextDetach { context, resource },
            Step::Unref { resource } => accel::Command::Unref { resource },
            Step::Submit { bytes } => accel::Command::Submit {
                context,
                bytes: u32::from(bytes),
            },
        };
        let payload = match step {
            Step::Submit { bytes } => Some((self.submit_address, u32::from(bytes))),
            _ => None,
        };
        self.deadline = now.saturating_add(ACCEL_NS);
        #[cfg(feature = "essai-lent")]
        {
            let delay = match step {
                Step::Capset { .. } if !core::mem::replace(&mut self.slowed, true) => {
                    Some(slow::DELAY_NS)
                }
                Step::Submit { .. } if self.mark == slow::LATE => Some(slow::DELAY_NS),
                Step::Submit { .. } if self.mark == slow::NEVER => Some(u64::MAX),
                _ => None,
            };
            if let Some(delay) = delay {
                self.held = Some((command, payload, now.saturating_add(delay)));
                return Ok(());
            }
        }
        self.launch(&command, payload)
    }

    fn launch(
        &mut self,
        command: &accel::Command,
        payload: Option<(u64, u32)>,
    ) -> Result<(), Fault> {
        // La réponse d'une soumission ne vient qu'une fois ses octets
        // exécutés (barrière sur la ligne de temps du contexte) : rien
        // n'est donc demandé à un contexte occupé, qui retiendrait la file
        // entière chez l'hôte.
        let fenced = matches!(command, accel::Command::Submit { .. })
            && !cfg!(feature = "essai-sans-barriere");
        let fence = fenced.then(|| {
            self.fence = self.fence.wrapping_add(1);
            self.fence
        });
        let sent = self.control.submit_accel(
            &mut self.control_ring,
            &mut self.slots,
            command,
            fence,
            fenced.then_some(CONTEXT_TIMELINE),
            payload,
        );
        // Hors d'un lot, toutes les cases sont libres sauf une au plus.
        if !matches!(sent, Ok(true)) {
            return Err(Fault::Broken);
        }
        self.flying = true;
        self.kick()
    }

    /// Quand une commande retenue pour l'essai sera lâchée.
    #[cfg(feature = "essai-lent")]
    fn held_until(&self) -> u64 {
        self.held.map_or(u64::MAX, |(_, _, at)| at)
    }

    #[cfg(not(feature = "essai-lent"))]
    #[allow(clippy::unused_self)]
    const fn held_until(&self) -> u64 {
        u64::MAX
    }

    /// Les capsets que la carte annonce ; 0 sans fenêtre de l'hôte.
    fn capsets(&mut self) -> u32 {
        let mut bytes = [0_u8; CONFIG_BYTES];
        if self.window.is_none()
            || self
                .transport
                .read_device_config(&mut self.common, &mut self.device, 0, &mut bytes)
                .is_err()
        {
            return 0;
        }
        Config::parse(&bytes).map_or(0, |config| config.capsets())
    }

    /// Attend le prochain retour de la file : par l'interruption si elle
    /// sert, sinon en relisant. Le lot attend depuis `start`, `behind` :
    /// derrière une commande accélérée ; trop, la carte est tenue pour
    /// cassée.
    fn idle(&mut self, seen: u32, start: u64, behind: bool) -> Result<(), Fault> {
        let now = clock_now(0).map_err(|_| Fault::Broken)?;
        let end = match wire_accel::silence(now.saturating_sub(start), behind) {
            Silence::Wait { until } => start.saturating_add(until),
            Silence::Held { until } => {
                self.overran = true;
                start.saturating_add(until)
            }
            Silence::Dead => return Err(Fault::Broken),
        };
        if self.interrupts {
            count(Wake::Sleep);
            match irq::sleep(seen, end) {
                Ok(true) => return Ok(()),
                Ok(false) => {
                    count(Wake::Late);
                    return Ok(());
                }
                Err(_) => {}
            }
        }
        count(Wake::Poll);
        spin_delay(POLL_NS).map_err(|_| Fault::Broken)
    }

    /// Envoie `commands`, la dernière avec une barrière si `fenced`, et
    /// attend toutes les réponses ; pendant ce temps, les interruptions ne
    /// réveillent pas le fil principal (la sonnette les garde).
    fn run(&mut self, commands: &[Command], fenced: bool) -> Result<Option<Reply>, Fault> {
        irq::begin();
        let result = self.batch(commands, fenced);
        irq::end();
        result
    }

    /// Écrit les octets que soumettra le prochain lot (un seul par lot, et
    /// un lot est fini quand il répond).
    fn load(&mut self, payload: &[u8]) -> Result<(), Fault> {
        self.copy.store(0, payload).map_err(|_| Fault::Broken)
    }

    fn batch(&mut self, commands: &[Command], fenced: bool) -> Result<Option<Reply>, Fault> {
        let mut info = None;
        let last = commands.len().saturating_sub(1);
        for (index, command) in commands.iter().enumerate() {
            let fence = (fenced && index == last).then(|| {
                self.fence = self.fence.wrapping_add(1);
                self.fence
            });
            let entries = match command {
                Command::Attach { entries, .. } => Some((
                    self.entries_address,
                    entries.saturating_mul(ENTRY_BYTES_U32),
                )),
                Command::Accel(accel::Command::Submit { bytes, .. }) => {
                    Some((self.copy_address, *bytes))
                }
                _ => None,
            };
            loop {
                match self.control.submit(
                    &mut self.control_ring,
                    &mut self.slots,
                    command,
                    fence,
                    entries,
                ) {
                    Ok(true) => break,
                    // Toutes les cases sont en vol : les vider d'abord.
                    Ok(false) => {
                        self.kick()?;
                        self.drain(&mut info)?;
                    }
                    Err(_) => return Err(Fault::Broken),
                }
            }
        }
        self.kick()?;
        self.drain(&mut info)?;
        Ok(info)
    }

    /// Une mémoire anonyme de `pages` pages, épinglée par le gestionnaire
    /// au rang `rank` et ouverte à la seule carte dans l'IOMMU, et la liste
    /// de ses pages écrite dans la zone des entrées ; rend aussi le nombre
    /// d'entrées.
    fn pin(&mut self, buffer: &mut Buffer, rank: u64, pages: u64) -> Option<(Pinned, u32)> {
        let memory = memory_create(pages).ok()?;
        let mut link = ScreenLink {
            endpoint: self.manager,
            buffer,
            timeout: Some(REGISTRY_TIMEOUT_NS),
        };
        let bytes = pages.saturating_mul(PAGE);
        // Le gestionnaire épingle la mémoire pour la carte (IOMMU) ; une
        // épingle ne se transmet pas : le pilote épingle les mêmes pages de
        // son côté pour en lire les adresses.
        if let Err(error) = registry::pin(&mut link, &self.claim, rank, memory, bytes) {
            let line = Line::new().text(b"gpu: image of ").decimal(pages);
            match error {
                registry::Error::Link(error) if unanswered(error) => {
                    unanswered_line(b"gpu", b"device manager", error, link.buffer.waited_ms())
                        .text(b", image of ")
                        .decimal(pages)
                        .text(b" pages not pinned")
                        .say();
                }
                registry::Error::Refused(state) => line
                    .text(b" pages not pinned by the device manager, state ")
                    .decimal(state)
                    .say(),
                registry::Error::Link(_) => line
                    .text(b" pages not pinned by the device manager, call refused")
                    .say(),
                registry::Error::Malformed => line
                    .text(b" pages not pinned by the device manager, malformed answer")
                    .say(),
            }
            let _ = handle_close(memory);
            return None;
        }
        let Ok(pin) = memory_pin(self.dma, memory) else {
            Line::new()
                .text(b"gpu: image of ")
                .decimal(pages)
                .text(b" pages not pinned")
                .say();
            let _ = handle_close(memory);
            return None;
        };
        let pinned = Pinned { memory, pin };
        let mut runs = Runs::new();
        let mut count = 0_u64;
        let mut fits = true;
        let mut write = |run: quartz_virtio_gpu::scanout::Run, entries: &mut Dma| {
            let at = count.saturating_mul(ENTRY_BYTES as u64);
            fits &= count < MAX_ENTRIES
                && u32::try_from(at).is_ok_and(|at| {
                    entries
                        .store(at, &command::entry(run.address, run.length))
                        .is_ok()
                });
            count = count.saturating_add(1);
        };
        for page in 0..pages {
            let Ok(address) = memory_pin_page(pin, page) else {
                pinned.release();
                return None;
            };
            if let Some(run) = runs.push(address) {
                write(run, &mut self.entries);
            }
        }
        if let Some(run) = runs.finish() {
            write(run, &mut self.entries);
        }
        match u32::try_from(count) {
            Ok(count) if fits && count > 0 => Some((pinned, count)),
            _ => {
                pinned.release();
                None
            }
        }
    }

    /// Fait l'image de balayage de définition `mode` et la montre, toute
    /// noire. Refusée avant toute commande (définition, épingle) : rien
    /// n'est créé sur la carte, le pilote reste sans image. Une mise en
    /// place refusée à mi-chemin laisse des ressources créées que rien ne
    /// défait : comptée comme une carte en faute, le processus finit et la
    /// carte est remise à zéro à la relance (relecture de la 0.36.0, m2).
    fn show(&mut self, buffer: &mut Buffer, mode: Mode) -> Result<(Flip, Pinned), Fault> {
        let flip = Flip::new(SCANOUT_ID, BACK_ID, mode).ok_or(Fault::Refused)?;
        let (pages, entries) = self
            .pin(buffer, RANK_SCANOUT, flip.pages())
            .ok_or(Fault::Refused)?;
        self.run(&flip.setup(SCANOUT, entries), true)
            .map_err(|_| Fault::Broken)?;
        Ok((flip, pages))
    }

    /// Les définitions offertes : celle de la sortie montrée.
    fn mode(&mut self) -> Result<Option<Mode>, Fault> {
        match self.run(&[Command::GetDisplayInfo], false)? {
            Some(Reply::DisplayInfo(info)) => Ok(info.mode(SCANOUT)),
            _ => Err(Fault::Broken),
        }
    }

    /// Relit la configuration : vrai si les définitions ont changé
    /// (l'événement est alors effacé).
    fn display_changed(&mut self) -> Result<bool, Fault> {
        let mut bytes = [0_u8; CONFIG_BYTES];
        self.transport
            .read_device_config(&mut self.common, &mut self.device, 0, &mut bytes)
            .map_err(|_| Fault::Broken)?;
        let config = Config::parse(&bytes).map_err(|_| Fault::Broken)?;
        if config.events() != 0 {
            self.device.write32(EVENTS_CLEAR, config.events());
        }
        Ok(config.display_changed())
    }

    fn cursor_command(&mut self, command: &Command) -> Result<(), Fault> {
        match self
            .cursor
            .submit(&mut self.cursor_ring, &mut self.cursor_area, command)
        {
            Ok(true) => {}
            // File pleine : la carte n'a pas lu les précédentes ; ce
            // mouvement est perdu, le suivant passera.
            Ok(false) => return Ok(()),
            Err(_) => return Err(Fault::Broken),
        }
        match self.cursor.needs_notification(&mut self.cursor_ring) {
            Ok(true) => Self::notify(&mut self.notify, self.cursor_notify, 1),
            Ok(false) => {}
            Err(_) => return Err(Fault::Broken),
        }
        Ok(())
    }

    fn broken(&mut self) -> bool {
        self.control.is_broken()
            || self.cursor.is_broken()
            || self.transport.check(&mut self.common).is_err()
    }
}

impl From<Broken> for Fault {
    fn from(_: Broken) -> Self {
        Self::Broken
    }
}

impl Lots for Card {
    fn run(&mut self, commands: &[Command], payload: &[u8]) -> Result<bool, Broken> {
        if !payload.is_empty() {
            self.load(payload).map_err(|_| Broken)?;
        }
        match Self::run(self, commands, true) {
            Ok(_) => Ok(true),
            Err(Fault::Refused) => Ok(false),
            Err(Fault::Broken) => Err(Broken),
        }
    }

    fn blank(&mut self, pages: u64) -> Option<u32> {
        let count = pages.div_ceil(BLANK_PAGES);
        if count == 0 || count > MAX_ENTRIES {
            return None;
        }
        let bytes = u32::try_from(BLANK_PAGES.saturating_mul(PAGE)).ok()?;
        for rank in 0..count {
            let at = u32::try_from(rank.saturating_mul(ENTRY_BYTES as u64)).ok()?;
            self.entries
                .store(at, &command::entry(self.blank_address, bytes))
                .ok()?;
        }
        u32::try_from(count).ok()
    }
}

/// Réclame les fonctions d'affichage dans l'ordre et rend la première qui
/// est virtio moderne.
fn claim_virtio(link: &mut ScreenLink<'_>) -> Option<(Claim, VirtioLayout)> {
    for rank in 0..CARDS {
        let claim = match registry::claim(link, CLASS_DISPLAY_OTHER, rank, PAGES) {
            Ok(Some(claim)) => claim,
            Ok(None) => break,
            Err(registry::Error::Link(error)) if unanswered(error) => {
                unanswered_line(b"gpu", b"device manager", error, link.buffer.waited_ms())
                    .text(b", serving none")
                    .say();
                return None;
            }
            Err(_) => continue,
        };
        if let Ok(Some(layout)) = registry::virtio(link, &claim) {
            return Some((claim, layout));
        }
    }
    say(b"gpu: no virtio-gpu card, serving none\n");
    None
}

/// Prend la fenêtre de l'hôte de la carte accélérée, et le dit au journal
/// (ses pages, jamais son adresse). `None` : la carte n'en a pas, ou le
/// gestionnaire ne la confie pas ; le 2D sert sans elle.
fn host_window(link: &mut ScreenLink<'_>, claim: &Claim) -> Option<Granted> {
    match registry::take_window(link, claim) {
        Ok(window) => {
            Line::new()
                .text(b"gpu: acceleration offered, host window of ")
                .decimal(window.bytes / PAGE)
                .text(b" pages")
                .say();
            Some(window)
        }
        Err(registry::Error::Refused(registry::STATUS_NONE)) => {
            say(b"gpu: acceleration offered, no host window: 2D only\n");
            None
        }
        Err(_) => {
            say(b"gpu: host window not given: 2D only\n");
            None
        }
    }
}

/// Réclame la carte, la remet à zéro et la met en service ; `endpoint` est
/// le point d'appel du pilote, où le second fil lève la notification des
/// interruptions. `None`, avec la raison au journal : pas de carte.
fn bring_up(link: &mut ScreenLink<'_>, endpoint: u64) -> Option<(Card, u16, bool)> {
    let (claim, layout) = claim_virtio(link)?;
    let address = claim.address;
    let refuse = |why| card_refused(address, why);
    let Ok(registers) = registry::take(link, &claim, What::Registers) else {
        refuse(b"registers not given");
        return None;
    };
    let Ok(dma) = registry::take(link, &claim, What::Dma) else {
        refuse(b"DMA pages not given");
        let _ = handle_close(registers);
        return None;
    };
    // Une interruption MSI-X, si le gestionnaire en a programmé une ;
    // virtio n'a pas de vecteur sans MSI-X : la file est alors relue.
    let vector = (claim.interrupt == Interrupt::MsiX)
        .then(|| registry::take(link, &claim, What::Interrupt).ok())
        .flatten();
    let mut held = Held {
        dma,
        vector,
        window: None,
    };
    let access = ACCESS_READ | ACCESS_WRITE;
    let pages = (claim.registers / PAGE).min(REGISTER_PAGES);
    let Ok(mapped) = Region::map(registers, REGISTERS_VA, pages, access) else {
        refuse(b"registers not mapped");
        let _ = handle_close(registers);
        let _ = handle_close(dma);
        held.close();
        return None;
    };
    let memory = memory_physical(dma)
        .and_then(|physical| Ok((Region::map(dma, DMA_VA, PAGES, access)?, physical)));
    let Ok((memory, physical)) = memory else {
        refuse(b"DMA pages not mapped");
        mapped.unmap();
        let _ = handle_close(registers);
        let _ = handle_close(dma);
        held.close();
        return None;
    };
    let ((views, registers_kept), (memory, memory_kept)) = (mapped.lasting(), memory.lasting());
    let card = start_card(
        link,
        (claim, layout),
        (views, memory, physical),
        &mut held,
        endpoint,
    );
    // Une carte en service garde tout pour la vie du pilote ; sinon, plus
    // aucune vue n'existe et tout est rendu.
    if card.is_none() {
        registers_kept.give_up(registers);
        memory_kept.give_up(dma);
        held.close();
    }
    card
}

/// Dit pourquoi la carte ne sert pas.
fn card_refused(address: u16, why: &'static [u8]) {
    place(Line::new().text(b"gpu: card at "), address)
        .text(b" refused (")
        .text(why)
        .text(b")")
        .say();
}

/// Ce qu'une carte tient en plus de ses projections.
struct Held {
    /// La part de l'arène, rendue avec sa projection.
    dma: u64,
    vector: Option<u64>,
    window: Option<Granted>,
}

impl Held {
    /// Rend l'interruption et la fenêtre de l'hôte.
    fn close(self) {
        for handle in [self.vector, self.window.map(|window| window.handle)] {
            handle.into_iter().for_each(|handle| {
                let _ = handle_close(handle);
            });
        }
    }
}

/// Remet la carte à zéro et la met en service, ses registres et ses pages
/// DMA projetés. `None`, avec la raison au journal : elle ne sert pas.
fn start_card(
    link: &mut ScreenLink<'_>,
    (claim, layout): (Claim, VirtioLayout),
    (registers, memory, physical): (Lasting, Lasting, u64),
    held: &mut Held,
    endpoint: u64,
) -> Option<(Card, u16, bool)> {
    let address = claim.address;
    let refuse = |why| card_refused(address, why);
    let (dma, vector) = (held.dma, held.vector);
    let mut common = Mmio::new(registers, layout.common);
    let Some(device) = layout.device.map(|region| Mmio::new(registers, region)) else {
        refuse(b"no device configuration");
        return None;
    };
    let mut transport = Transport::new(&located(&layout));
    if !reset(&mut transport, &mut common) {
        refuse(b"does not reset");
        return None;
    }
    // L'accélération est demandée avec le 2D ; elle n'est tenue que si la
    // carte offre ses trois fonctionnalités ensemble (un bit accepté seul
    // reste sans emploi : aucune commande accélérée ne part).
    let Ok(features) = transport.negotiate(&mut common, accel::WANTED) else {
        refuse(b"features");
        return None;
    };
    // La fenêtre de l'hôte n'est demandée que pour une carte accélérée.
    let window = accel::offered(features)
        .then(|| host_window(link, &claim))
        .flatten();
    held.window = window;
    let event_index = features.bits() & EVENT_IDX != 0;
    // Le vecteur annonce les retours de la file de contrôle et les
    // changements de la configuration ; celle du curseur n'en a pas (le
    // pilote reprend ses cases à l'envoi suivant). Une carte qui refuse
    // le vecteur est en faute (virtio : le pilote le dit au périphérique).
    let msix = vector.is_some();
    if msix && transport.set_config_vector(&mut common, VECTOR).is_err() {
        refuse(b"interrupt vector");
        return None;
    }
    let control_vector = if msix { VECTOR } else { NO_VECTOR };
    let mut control_ring = Dma::new(memory, CONTROL_RING_PAGE, 1);
    let mut cursor_ring = Dma::new(memory, CURSOR_RING_PAGE, 1);
    let area = |page: u64| physical.saturating_add(page.saturating_mul(PAGE));
    let queues = transport.queue_count();
    let control = (queues >= 2)
        .then(|| {
            enable::<CONTROL>(
                &mut transport,
                &mut common,
                &mut control_ring,
                physical,
                Slot {
                    index: 0,
                    ring_page: CONTROL_RING_PAGE,
                    vector: control_vector,
                },
                event_index,
            )
        })
        .flatten();
    let cursor = control
        .is_some()
        .then(|| {
            enable::<CURSOR>(
                &mut transport,
                &mut common,
                &mut cursor_ring,
                physical,
                Slot {
                    index: 1,
                    ring_page: CURSOR_RING_PAGE,
                    vector: NO_VECTOR,
                },
                event_index,
            )
        })
        .flatten();
    let (Some((control_queue, control_notify)), Some((cursor_queue, cursor_notify))) =
        (control, cursor)
    else {
        refuse(b"queues");
        transport.give_up(&mut common);
        return None;
    };
    let control = Control::new(control_queue, area(SLOTS_PAGE));
    let cursor = Cursor::new(cursor_queue, area(CURSOR_AREA_PAGE));
    if u64::from(control.area_bytes()) > SLOTS_PAGES * PAGE || u64::from(cursor.area_bytes()) > PAGE
    {
        refuse(b"command areas");
        transport.give_up(&mut common);
        return None;
    }
    let mut card = Card {
        transport,
        common,
        notify: Mmio::new(registers, layout.notify),
        device,
        control,
        control_ring,
        slots: Dma::new(memory, SLOTS_PAGE, SLOTS_PAGES),
        control_notify,
        cursor,
        cursor_ring,
        cursor_area: Dma::new(memory, CURSOR_AREA_PAGE, 1),
        cursor_notify,
        entries: Dma::new(memory, ENTRIES_PAGE, ENTRIES_PAGES),
        entries_address: area(ENTRIES_PAGE),
        dma,
        manager: link.endpoint,
        claim,
        interrupts: false,
        fence: 0,
        window,
        capsets: 0,
        capset: [0; accel::MAX_CAPSET_BYTES as usize],
        submit: Dma::new(memory, SUBMIT_PAGE, 1),
        submit_address: area(SUBMIT_PAGE),
        copy: Dma::new(memory, COPY_PAGE, 1),
        copy_address: area(COPY_PAGE),
        blank_address: area(BLANK_PAGE),
        flying: false,
        deadline: 0,
        overran: false,
        landed: None,
        #[cfg(feature = "essai-lent")]
        held: None,
        #[cfg(feature = "essai-lent")]
        mark: 0,
        #[cfg(feature = "essai-lent")]
        slowed: false,
    };
    // Noires, avant que la carte serve.
    let mut blank = Dma::new(memory, BLANK_PAGE, BLANK_PAGES);
    for page in 0..BLANK_PAGES {
        let at = u32::try_from(page.saturating_mul(PAGE)).unwrap_or(u32::MAX);
        if blank.store(at, &[0; 4096]).is_err() {
            refuse(b"blank pages not written");
            return None;
        }
    }
    if card.transport.driver_ok(&mut card.common).is_err() {
        refuse(b"does not start");
        return None;
    }
    // Le second fil ne part qu'une fois la carte en marche ; s'il ne part
    // pas, la file est relue.
    card.interrupts = msix && vector.is_some_and(|vector| irq::start(vector, endpoint));
    // Le capset de Venus sera cherché sans retenir le pilote
    // (`quartz_wire::accel::Server`) : une carte lente à le donner ne
    // retarde que l'accélération.
    card.capsets = card.capsets();
    Some((card, address, features.bits() & FEATURE_EDID != 0))
}

/// Le pilote en service : la carte, ce que la sortie montre, le curseur.
struct Driver {
    card: Card,
    /// L'image du client, celle d'un moteur de rendu, ou la neutre.
    stage: Stage,
    /// Les pages de l'image du client.
    pages: Option<Pinned>,
    /// Dit au journal : une image d'un moteur montrée ; aucune ne le sera.
    told_shown: bool,
    told_refused: bool,
    cursor: Option<Pinned>,
    /// Place du curseur, ramenée dans l'écran ; vrai s'il est montré.
    pointer: (u32, u32),
    shown: bool,
    /// Point actif de la forme.
    hot: (u32, u32),
}

impl Driver {
    fn mode(&self) -> Option<(u32, u32)> {
        self.stage.flip().map(|flip| {
            let mode = flip.shown().mode();
            (mode.width(), mode.height())
        })
    }

    /// Montre une image de définition `mode`, à la place de l'ancienne.
    fn replace(&mut self, buffer: &mut Buffer, mode: Mode) -> Result<(), Fault> {
        // L'ancienne éteinte et défaite : ses pages ne sont rendues qu'une
        // fois la carte d'accord.
        self.stage.close(&mut self.card)?;
        if let Some(old) = self.pages.take() {
            old.release();
        }
        let (flip, pages) = self.card.show(buffer, mode)?;
        self.pages = Some(pages);
        if !self.stage.install(flip) {
            return Err(Fault::Broken);
        }
        Line::new()
            .text(b"gpu: scanout ")
            .decimal(u64::from(mode.width()))
            .text(b"x")
            .decimal(u64::from(mode.height()))
            .text(b" shown, ")
            .decimal(flip.pages())
            .text(b" pages pinned")
            .say();
        if self.shown {
            self.update_cursor(true)?;
        }
        Ok(())
    }

    /// Retire de l'écran l'image dont l'offre a fini, au profit de l'image
    /// neutre : celle du client peut être ancienne, il la présentera.
    fn dismiss(&mut self, offered: impl Fn(u32) -> bool) -> Result<(), Fault> {
        if self.stage.retire(offered, &mut self.card)? {
            say(b"gpu: renderer image ended, neutral image shown\n");
        }
        Ok(())
    }

    /// Montre l'image offerte par le moteur de rendu, copiée par la carte ;
    /// rend les zones et leurs pixels.
    fn show_blob(&mut self, offer: Offer, rects: &gpu::Rects) -> Result<(u64, u64), Fault> {
        let picture = Picture {
            resource: offer.resource,
            width: offer.width,
            height: offer.height,
            stride: offer.stride,
        };
        let rects = rects.iter().flatten().copied();
        let done = self.stage.show(picture, rects, &mut self.card)?;
        if done.is_some() && !self.told_shown {
            self.told_shown = true;
            say(b"gpu: image of the renderer shown, copied by the card alone\n");
        }
        if self.stage.refused() && !self.told_refused {
            self.told_refused = true;
            say(b"gpu: no copy context, images of the renderer not shown\n");
        }
        done.ok_or(Fault::Refused)
    }

    /// Présente l'image du client ; rend les zones présentées et leurs
    /// pixels (les siennes, sans le retard de l'image cachée).
    fn present(&mut self) -> Result<(u64, u64), Fault> {
        self.stage.present(&mut self.card)?.ok_or(Fault::Refused)
    }

    /// L'image du curseur, faite à la première demande. Refusée (épingle,
    /// ou commande refusée par la carte) : `None`, rien de gardé. Carte en
    /// faute (une échéance du lot comprise) : l'erreur, et le processus
    /// finit ; les commandes peuvent être encore en vol, ni l'image ni la
    /// zone des entrées ne sont rendues ou réécrites (relecture de la
    /// 0.36.0, M2).
    fn ensure_cursor(&mut self, buffer: &mut Buffer) -> Result<Option<u64>, Fault> {
        if self.cursor.is_none() {
            let pages = u64::from(CURSOR_SIDE)
                .saturating_mul(u64::from(CURSOR_SIDE))
                .saturating_mul(4)
                / PAGE;
            let Some((pinned, entries)) = self.card.pin(buffer, RANK_CURSOR, pages) else {
                return Ok(None);
            };
            let commands = [
                Command::Create {
                    id: CURSOR_ID,
                    format: command::FORMAT_B8G8R8A8,
                    width: CURSOR_SIDE,
                    height: CURSOR_SIDE,
                },
                Command::Attach {
                    id: CURSOR_ID,
                    entries,
                },
            ];
            match self.card.run(&commands, false) {
                Ok(_) => self.cursor = Some(pinned),
                Err(Fault::Refused) => {
                    pinned.release();
                    return Ok(None);
                }
                Err(Fault::Broken) => return Err(Fault::Broken),
            }
        }
        Ok(self.cursor.as_ref().map(|pinned| pinned.memory))
    }

    /// Prend la forme de l'image du curseur et le montre (`show`) ou le
    /// cache.
    fn update_cursor(&mut self, show: bool) -> Result<(), Fault> {
        let (x, y) = self.pointer;
        let (hot_x, hot_y) = self.hot;
        self.shown = show;
        let id = if show && self.cursor.is_some() {
            CURSOR_ID
        } else {
            0
        };
        self.card.cursor_command(&Command::UpdateCursor {
            scanout: SCANOUT,
            x,
            y,
            id,
            hot_x,
            hot_y,
        })
    }

    fn cursor_set(&mut self, hot_x: u32, hot_y: u32) -> Result<(), Fault> {
        if self.cursor.is_none() {
            return Err(Fault::Refused);
        }
        let side = command::Rect {
            x: 0,
            y: 0,
            width: CURSOR_SIDE,
            height: CURSOR_SIDE,
        };
        self.card.run(
            &[Command::Transfer {
                id: CURSOR_ID,
                rect: side,
                offset: 0,
            }],
            false,
        )?;
        self.hot = (hot_x, hot_y);
        self.update_cursor(true)?;
        Line::new()
            .text(b"gpu: cursor 64x64 shown, hot ")
            .decimal(u64::from(hot_x))
            .text(b",")
            .decimal(u64::from(hot_y))
            .say();
        Ok(())
    }

    fn cursor_move(&mut self, x: i32, y: i32) -> Result<(), Fault> {
        let (width, height) = self.mode().unwrap_or((1, 1));
        let fit = |value: i32, limit: u32| {
            u32::try_from(value).map_or(0, |value| value.min(limit.saturating_sub(1)))
        };
        self.pointer = (fit(x, width), fit(y, height));
        if !self.shown {
            return Ok(());
        }
        let (x, y) = self.pointer;
        self.card.cursor_command(&Command::MoveCursor {
            scanout: SCANOUT,
            x,
            y,
        })
    }

    /// La carte a-t-elle changé de définition ? Rend la nouvelle, une fois
    /// montrée.
    fn follow(&mut self, buffer: &mut Buffer) -> Result<Option<(u32, u32)>, Fault> {
        if !self.card.display_changed()? {
            return Ok(None);
        }
        let Some(mode) = self.card.mode()? else {
            return Ok(None);
        };
        if Some((mode.width(), mode.height())) == self.mode() {
            return Ok(None);
        }
        say(b"gpu: display changed\n");
        self.replace(buffer, mode)?;
        Ok(self.mode())
    }
}

/// Répond `words` avec un double de `memory` réduit à lire, écrire et
/// projeter.
fn grant(buffer: &mut Buffer, memory: u64, words: Words) -> Words {
    let granted = Rights::READ.union(Rights::WRITE).union(Rights::MAP);
    let Ok(double) = handle_duplicate(memory, rights(granted.union(Rights::TRANSFER)), 0, 0) else {
        return gpu::status(gpu::STATUS_DEVICE);
    };
    buffer.attach(double, granted);
    if reply(message_info(0, 1, gpu::LABEL, false), words).is_err() {
        // Tout ou rien : le double n'est pas parti.
        let _ = handle_close(double);
        return gpu::status(gpu::STATUS_BAD_REQUEST);
    }
    // Réponse déjà faite.
    [u64::MAX; 4]
}

/// Sert `call` ; rend la réponse à faire (`[u64::MAX; 4]` : déjà faite),
/// ou la carte en faute.
fn serve(
    server: &mut Server,
    driver: &mut Driver,
    buffer: &mut Buffer,
    call: &Call,
    showable: impl Fn(u32) -> Result<Offer, u64>,
) -> Result<Words, Fault> {
    let refused = |fault| match fault {
        Fault::Refused => Ok(gpu::status(gpu::STATUS_DEVICE)),
        Fault::Broken => Err(Fault::Broken),
    };
    match server.decide(call) {
        Action::Reply(words) => Ok(words),
        Action::GrantScanout(words) => match driver.pages.as_ref() {
            Some(pages) => {
                // Une image prise : tout est à présenter.
                driver.stage.add_all();
                Ok(grant(buffer, pages.memory, words))
            }
            None => Ok(gpu::status(gpu::STATUS_DEVICE)),
        },
        Action::GrantCursor(words) => match driver.ensure_cursor(buffer)? {
            Some(memory) => Ok(grant(buffer, memory, words)),
            None => Ok(gpu::status(gpu::STATUS_DEVICE)),
        },
        Action::Damage(rects) => {
            driver.stage.add(rects.iter().flatten().copied());
            Ok(Server::ok())
        }
        Action::Present(rects) => {
            driver.stage.add(rects.iter().flatten().copied());
            match driver.present() {
                Ok((count, pixels)) => Ok(Server::presented(count, pixels)),
                Err(fault) => refused(fault),
            }
        }
        Action::ShowBlob { resource, rects } => {
            let fits = |offer: &Offer| Some((offer.width, offer.height)) == driver.mode();
            let shown = showable(resource);
            match shown.and_then(|offer| fits(&offer).then_some(offer).ok_or(gpu::STATUS_NO_BLOB)) {
                Ok(offer) => match driver.show_blob(offer, &rects) {
                    Ok((count, pixels)) => Ok(Server::presented(count, pixels)),
                    Err(fault) => refused(fault),
                },
                Err(refusal) => Ok(gpu::status(refusal)),
            }
        }
        Action::CursorSet { hot_x, hot_y } => match driver.cursor_set(hot_x, hot_y) {
            Ok(()) => Ok(Server::ok()),
            Err(fault) => refused(fault),
        },
        Action::CursorMove { x, y } => match driver.cursor_move(x, y) {
            Ok(()) => Ok(Server::ok()),
            Err(fault) => refused(fault),
        },
        Action::CursorHide => match driver.update_cursor(false) {
            Ok(()) => Ok(Server::ok()),
            Err(fault) => refused(fault),
        },
    }
}

/// Ce que le pilote a déjà dit au journal de l'accélération : chaque état
/// une fois, les refus comptés.
#[derive(Default)]
struct Told {
    capset: bool,
    stuck: bool,
    broken: bool,
    held: bool,
    /// Octets condamnés déjà dits.
    condemned: u64,
    /// Refus de la carte au-delà desquels le compte est redit.
    refusals: u32,
    /// Appels refusés avant toute lecture ([`wire_accel::Route::Denied`]).
    denied: u32,
}

/// Un tour de l'accélération.
struct Turn<'a> {
    driver: &'a mut Driver,
    lent: &'a mut Lent,
    /// Une reprise que le noyau n'a pas prise : son issue est déjà connue.
    unasked: Option<()>,
}

/// Les poignées d'auteur des blobs confiés, par case : elles seules
/// permettent de les reprendre.
type Lent = [Option<u64>; wire_accel::MAX_BLOBS];

impl wire_accel::Duty for Turn<'_> {
    type Error = Fault;

    fn hear(&mut self) -> Result<Option<wire_accel::Answer>, Fault> {
        // Avant la carte, et à part : les deux peuvent être venues, si la carte
        // se taisait pendant la reprise.
        if let Some(done) = self.unasked.take().map(|()| false).or_else(recall::take) {
            return Ok(Some(wire_accel::Answer::Recalled { done }));
        }
        let card = &mut self.driver.card;
        card.poll()?;
        #[cfg(feature = "essai-lent")]
        if let Some((command, payload, at)) = card.held
            && clock_now(0).is_ok_and(|now| now >= at)
        {
            card.held = None;
            card.launch(&command, payload)?;
        }
        Ok(card.landed.take())
    }

    fn overran(&mut self) -> bool {
        let overran = core::mem::take(&mut self.driver.card.overran);
        if overran {
            say(b"gpu: screen held behind an accelerated command, its session is closed\n");
        }
        overran
    }

    /// L'heure est relue : un tour peut durer (l'écran). Illisible, le délai est passé.
    fn late(&self) -> bool {
        clock_now(0).map_or(true, |now| now >= self.driver.card.deadline)
    }

    fn retire(&mut self, server: &wire_accel::Server) -> Result<(), Fault> {
        self.driver
            .dismiss(|resource| server.offered(resource).is_some())
    }

    fn send(&mut self, step: wire_accel::Step) -> Result<(), Fault> {
        let card = &mut self.driver.card;
        // L'heure du départ, pas celle du début du tour : l'image a pu mettre
        // longtemps à quitter l'écran juste avant.
        let now = clock_now(0).unwrap_or(0);
        if let wire_accel::Step::Revoke { slot, .. } = step {
            card.deadline = now.saturating_add(ACCEL_NS);
            // Refusée par le noyau, la poignée d'auteur reste ouverte, et n'est
            // plus redemandée : sa plage est condamnée, et c'est à la mort du
            // pilote que le noyau reprend ce qu'il n'a pas repris.
            let author = self.lent.get_mut(slot).and_then(Option::take);
            if !author.is_some_and(recall::ask) {
                self.unasked = Some(());
            }
            return Ok(());
        }
        card.send(step, now)
    }
}

/// Cette poignée peut-elle être un témoin de vie : une mémoire que personne ne
/// peut reprendre ? Son auteur, qui l'aurait reprise, resterait en vie sans
/// elle, ou mourrait sans qu'elle le dise. Le noyau ne le dit qu'en refusant
/// de la projeter à qui n'accepte pas de la perdre ; elle doit donc porter les
/// droits lire et projeter. Rien n'y est lu.
///
/// Ce qui ne se sait pas : qui la paie. Un client peut joindre la mémoire
/// d'un autre ; il ne trompe que sur sa propre mort, et ses blobs seuls restent.
fn sure(handle: u64) -> bool {
    let memory =
        handle_info(handle, 0).is_ok_and(|info| info.word & 0xFF == ObjectType::Memory as u64);
    // Contre-essai : une mémoire qui se reprend passe pour un témoin.
    if cfg!(feature = "essai-temoin") {
        return memory;
    }
    memory
        && Region::map(handle, WITNESS_VA, 1, ACCESS_READ)
            .map(|region| region.unmap())
            .is_ok()
}

/// Marque lue dans l'image de démarrage : cette construction n'est pas
/// livrable.
#[cfg(feature = "essai-temoin")]
#[used]
static TEST_BUILD: [u8; 36] = *b"QUARTZ-TEST-BUILD: gpu essai-temoin\n";

/// L'accélération côté pilote : la session, le témoin de vie du moteur de
/// rendu, ce qui a été dit au journal.
struct Accel {
    server: wire_accel::Server,
    /// La mémoire que le moteur de rendu dit payer : [`peer_gone`] y voit
    /// sa mort. Le noyau ne dit pas qui paie : cela suffit
    /// à fermer une session, pas à réemployer ses plages, que le noyau reprend
    /// d'abord ([`recall`]).
    lifeline: Option<u64>,
    next_sweep: u64,
    /// De quoi reprendre chaque blob confié.
    lent: Lent,
    /// La carte offre-t-elle l'accélération ?
    offered: bool,
    /// Avant cet instant, rien n'est demandé à la carte, et tout « plus
    /// tard » est répondu : le repos d'un pilote relancé.
    opens: u64,
    /// Quand faire le pas suivant de la première image d'un moteur, si
    /// personne n'appelle d'ici là ; rien à préparer : jamais.
    prepares: Ahead,
    /// Une séance vient de s'ouvrir.
    greeted: bool,
    told: Told,
}

impl Accel {
    /// Regarde, une fois par [`SWEEP_NS`], si le moteur de rendu vit
    /// encore ; mort, tout ce que sa session tient sera rendu à la carte.
    fn sweep(&mut self, now: u64) {
        let Some(handle) = self.lifeline else {
            return;
        };
        if self.server.at_rest() {
            // Session fermée : il n'y a plus rien à rendre à sa mort.
            let _ = handle_close(handle);
            self.lifeline = None;
            return;
        }
        if now < self.next_sweep {
            return;
        }
        self.next_sweep = now.saturating_add(SWEEP_NS);
        if peer_gone(handle) {
            let blobs = self.server.live().count();
            // Dit avant d'être fait : ce que la carte rend est dit par
            // `tell` (« nothing held »), et rien ne l'est tant que
            // l'accélération est suspendue.
            self.server.client_gone();
            let _ = handle_close(handle);
            self.lifeline = None;
            Line::new()
                .text(b"gpu: renderer gone, ")
                .decimal(blobs as u64)
                .text(b" blobs to give back to the card")
                .say();
        }
    }

    /// Fait avancer la session sans jamais attendre la carte
    /// ([`wire_accel::pump`]).
    fn pump(&mut self, driver: &mut Driver, now: u64) -> Result<(), Fault> {
        if now < self.opens {
            return Ok(());
        }
        let lent = &mut self.lent;
        let mut turn = Turn {
            driver,
            lent,
            unasked: None,
        };
        wire_accel::pump(&mut self.server, &mut turn)
    }

    /// Un appel vient d'arriver : la préparation attend que le pilote soit
    /// rendu à lui-même ([`Ahead::called`]).
    fn put_off(&mut self) {
        self.prepares.called(clock_now(0).unwrap_or(0));
    }

    /// Fait un pas de la première image d'un moteur ([`Stage::prepare`]), s'il
    /// est dû ([`Ahead::due`]).
    fn prepare(&mut self, driver: &mut Driver, now: u64) -> Result<(), Fault> {
        if core::mem::take(&mut self.greeted) {
            driver.stage.expect();
        }
        if self.prepares.due(now, self.server.flying()) {
            let done = driver.stage.prepare(&mut driver.card)?;
            self.prepares.done(now, done == Prepared::More);
        }
        Ok(())
    }

    /// Dit au journal ce qui a changé : chaque état une fois, les refus de
    /// la carte au premier puis à chaque décuple.
    fn tell(&mut self) {
        let server = &self.server;
        if self.offered && !self.told.capset && !server.probing() {
            self.told.capset = true;
            match server.capset() {
                Some((version, bytes)) => Line::new()
                    .text(b"gpu: venus capset version ")
                    .decimal(u64::from(version))
                    .text(b", ")
                    .decimal(u64::from(bytes))
                    .text(b" bytes")
                    .say(),
                None => say(b"gpu: no venus capset: 2D only\n"),
            }
        }
        if server.stuck() != self.told.stuck {
            self.told.stuck = server.stuck();
            say(if server.stuck() && server.recalling() {
                b"gpu: blob long to take back from the renderer, acceleration suspended\n"
                    as &[u8]
            } else if server.stuck() {
                b"gpu: accelerated command unanswered, acceleration suspended\n"
            } else {
                b"gpu: late answer taken, acceleration resumes\n"
            });
        }
        if server.broken() && !self.told.broken {
            self.told.broken = true;
            say(b"gpu: state of the card unknown, acceleration closed\n");
        }
        if server.refusals() > self.told.refusals {
            Line::new()
                .text(b"gpu: accelerated commands refused by the card: ")
                .decimal(u64::from(server.refusals()))
                .say();
            self.told.refusals = server.refusals().saturating_mul(10).saturating_sub(1);
        }
        let condemned = server.condemned();
        if condemned > self.told.condemned {
            Line::new()
                .text(b"gpu: range not taken back, condemned until the driver starts again: ")
                .decimal(condemned / PAGE)
                .text(b" pages in all")
                .say();
        }
        self.told.condemned = condemned;
        let held = server.held();
        if self.told.held && !held {
            say(b"gpu: accelerated session closed, nothing held\n");
        }
        self.told.held = held;
    }

    /// Un appel refusé avant toute lecture : dit au premier, puis à chaque
    /// décuple.
    fn denied(&mut self) {
        self.told.denied = self.told.denied.saturating_add(1);
        let count = self.told.denied;
        if is_power_of_ten(count) {
            Line::new()
                .text(b"gpu: calls denied (screen and acceleration are held apart): ")
                .decimal(u64::from(count))
                .say();
        }
    }

    /// Jusqu'à quand le pilote peut dormir sans rien manquer de
    /// l'accélération.
    fn wake(&self, card: Option<&Card>, now: u64, interrupts: bool) -> u64 {
        let sweep = if self.lifeline.is_some() {
            self.next_sweep
        } else {
            u64::MAX
        };
        let sweep = sweep.min(self.prepares.wake(self.server.flying()));
        let Some(card) = card else {
            return sweep;
        };
        if now < self.opens {
            return if self.offered {
                sweep.min(self.opens)
            } else {
                sweep
            };
        }
        let flight = if !self.server.flying() && !self.server.recalling_aside() {
            u64::MAX
        } else if self.server.recalling() || self.server.recalling_aside() {
            // Aucune interruption ne dit la fin d'une reprise.
            now.saturating_add(if now >= card.deadline {
                EVENTS_NS
            } else {
                ACCEL_POLL_NS
            })
        } else if self.server.stuck() {
            // Plus de délai à constater : seule la réponse tardive compte.
            if interrupts {
                u64::MAX
            } else {
                now.saturating_add(EVENTS_NS)
            }
        } else if interrupts {
            card.deadline
        } else {
            card.deadline.min(now.saturating_add(ACCEL_POLL_NS))
        };
        sweep.min(flight).min(card.held_until())
    }

    /// Sert une demande du moteur de rendu, et y répond. Rien n'attend la
    /// carte ici. `handle` : la poignée jointe à l'appel, prise si elle
    /// est gardée.
    fn serve(
        &mut self,
        card: Option<&mut Card>,
        buffer: &mut Buffer,
        call: &Call,
        handle: &mut Option<u64>,
    ) -> Result<(), Fault> {
        let answer = |words: Words| {
            // Un client mort entre-temps n'attend plus de réponse.
            let _ = reply(message_info(0, 0, wire_accel::LABEL, false), words);
        };
        // Un « bonjour » donne une mémoire : la mort du client ne se voit
        // que par elle. Autre chose n'est pas un témoin de vie.
        if handle.is_some_and(|handle| !sure(handle)) {
            answer(wire_accel::status(wire_accel::STATUS_BAD_REQUEST));
            return Ok(());
        }
        let pending = wire_accel::status(wire_accel::STATUS_PENDING);
        let device = wire_accel::status(wire_accel::STATUS_DEVICE);
        match (self.server.decide(call), card) {
            (wire_accel::Action::Reply(words), _) => answer(words),
            (wire_accel::Action::Hello, _) => {
                if let Some(old) = core::mem::replace(&mut self.lifeline, handle.take()) {
                    let _ = handle_close(old);
                }
                self.next_sweep = 0;
                answer(pending);
            }
            (wire_accel::Action::Started, _) => answer(pending),
            (wire_accel::Action::Submit { bytes }, Some(card)) => {
                let data = buffer.data();
                let data = data.get(..usize::from(bytes)).unwrap_or(&[]);
                if card.submit.store(0, data).is_err() {
                    return Err(Fault::Broken);
                }
                #[cfg(feature = "essai-lent")]
                if let Some(mark) = data.get(4..).and_then(<[u8]>::first_chunk::<4>) {
                    card.mark = u32::from_le_bytes(*mark);
                }
                answer(pending);
            }
            (wire_accel::Action::Greet(words), Some(card)) => {
                // Le capset part en octets joints, tel que la carte l'a
                // donné.
                let len = self.server.capset().map_or(0, |(_, bytes)| bytes);
                let bytes = usize::try_from(len).unwrap_or(0);
                buffer.set_data(card.capset.get(..bytes).unwrap_or(&[]));
                let info = message_info(u64::from(len), 0, wire_accel::LABEL, false);
                let _ = reply(info, words);
                self.prepares.begin(clock_now(0).unwrap_or(0));
                self.greeted = true;
            }
            (
                wire_accel::Action::Grant {
                    slot,
                    offset,
                    bytes,
                    shareable,
                    words,
                },
                Some(card),
            ) => {
                // La poignée du client : ce blob de la fenêtre, rien de
                // plus, sans cache quel que soit le mode que l'hôte dit
                // (le noyau ne sait pas encore projeter une mémoire de
                // périphérique en cache normal ; le mode est rendu au
                // client, qui le sait).
                let shared = Rights::READ.union(Rights::WRITE).union(Rights::MAP);
                let sent = shared.union(Rights::TRANSFER);
                // Demandé partageable, le client peut la confier à son tour ;
                // reprise ici, elle l'est aussi à celui qui l'a reçue.
                let kept = if shareable { sent } else { shared };
                // L'auteur seul peut la reprendre : le droit ne se copie pas,
                // et le client reçoit un double.
                let wanted = sent.union(Rights::DUPLICATE).union(Rights::REVOKE);
                let derived = card.window.and_then(|window| {
                    memory_derive(
                        window.handle,
                        offset / PAGE,
                        bytes / PAGE,
                        rights(wanted),
                        0,
                    )
                    .ok()
                });
                let double =
                    derived.and_then(|author| handle_duplicate(author, rights(sent), 0, 0).ok());
                let given = double.is_some_and(|double| {
                    buffer.attach(double, kept);
                    let sent = reply(message_info(0, 1, wire_accel::LABEL, false), words).is_ok();
                    if !sent {
                        // Tout ou rien : la poignée n'est pas partie.
                        let _ = handle_close(double);
                    }
                    sent
                });
                if let Some(lent) = self.lent.get_mut(slot).filter(|_| given) {
                    *lent = derived;
                } else if let Some(author) = derived {
                    let _ = handle_close(author);
                }
                // Pas confié : le blob est rendu à la carte.
                self.server.granted(slot, given);
                if !given {
                    answer(device);
                }
            }
            // Sans carte, la session ne commence rien.
            (_, None) => answer(device),
        }
        Ok(())
    }
}

/// `count` est-il une puissance de dix ?
const fn is_power_of_ten(count: u32) -> bool {
    let mut power = 1_u32;
    loop {
        if power == count {
            return true;
        }
        match power.checked_mul(10) {
            Some(next) if next <= count => power = next,
            _ => return false,
        }
    }
}

/// Réclame la carte et montre sa première image ; `None` : pas de carte.
fn start(buffer: &mut Buffer, manager: u64, endpoint: u64) -> Option<Driver> {
    let (mut card, address, edid) = bring_up(
        &mut ScreenLink {
            endpoint: manager,
            buffer,
            timeout: Some(REGISTRY_TIMEOUT_NS),
        },
        endpoint,
    )?;
    let line = place(Line::new().text(b"gpu: virtio-gpu at "), address);
    let mode = match card.mode() {
        Ok(Some(mode)) => mode,
        Ok(None) => {
            line.text(b", no display enabled").say();
            return None;
        }
        Err(_) => fail(b"display info", EXIT_CARD),
    };
    let mut line = line
        .text(b", display ")
        .decimal(u64::from(mode.width()))
        .text(b"x")
        .decimal(u64::from(mode.height()));
    if edid {
        match card.run(&[Command::GetEdid { scanout: SCANOUT }], false) {
            Ok(Some(Reply::Edid(Some(read)))) => {
                line = line
                    .text(b", screen ")
                    .hardware(HardwareText::maker(read.maker()));
            }
            Ok(_) | Err(Fault::Refused) => line = line.text(b", screen unreadable"),
            Err(Fault::Broken) => fail(b"edid", EXIT_CARD),
        }
    }
    line.say();
    say(if card.interrupts {
        b"gpu: msi-x interrupts, scanout double buffered\n" as &[u8]
    } else {
        b"gpu: no interrupt, queue polled, scanout double buffered\n"
    });
    let mut driver = Driver {
        card,
        stage: Stage::new(Names {
            scanout: SCANOUT,
            context: COPY_CONTEXT,
            neutral: NEUTRAL_ID,
        }),
        pages: None,
        told_shown: false,
        told_refused: false,
        cursor: None,
        pointer: (0, 0),
        shown: false,
        hot: (0, 0),
    };
    match driver.replace(buffer, mode) {
        Ok(()) => Some(driver),
        // Image refusée avant toute commande (le gestionnaire n'a pas
        // épinglé, par exemple) : rien n'est créé sur la carte ; le pilote
        // reste en vie sans image, le compositeur l'apprend.
        Err(Fault::Refused) => {
            say(b"gpu: first scanout refused, serving none\n");
            None
        }
        Err(Fault::Broken) => fail(b"first scanout", EXIT_CARD),
    }
}

/// Suit les changements de définition de la carte signalés par une
/// interruption : relit, puis relit encore si une interruption a sonné
/// pendant les lots de la relecture (un second changement).
fn settle(mut driver: Option<&mut Driver>, server: &mut Server, buffer: &mut Buffer) {
    if !irq::settle(|| follow(driver.as_deref_mut(), server, buffer)) {
        say(b"gpu: display keeps changing, left to the next call\n");
    }
}

/// Suit un changement de définition de la carte.
fn follow(driver: Option<&mut Driver>, server: &mut Server, buffer: &mut Buffer) {
    if let Some(driver) = driver {
        match driver.follow(buffer) {
            Ok(Some(mode)) => server.set_mode(Some(mode)),
            Ok(None) => {}
            Err(Fault::Refused) => server.set_mode(None),
            Err(Fault::Broken) => fail(b"card broken", EXIT_CARD),
        }
    }
}

// Le point d'entrée que `basalte-sys` appelle doit garder son nom, et le
// tampon de messages se prend au mot de départ : ce sont, avec le
// tremplin du fil des interruptions (`irq`), les seuls `unsafe` du service.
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
    let Some(endpoint) = block.handle(Cap::Receive).map(u64::from) else {
        fail(b"no receive capability", EXIT_KERNEL)
    };
    let manager = block
        .find(|cap| matches!(cap, Cap::Registry(..)))
        .and_then(|grant| grant.handle)
        .map(u64::from);
    let Some(manager) = manager else {
        fail(b"no registry capability", EXIT_KERNEL)
    };

    let mut driver = start(&mut buffer, manager, endpoint);
    // Sur interruption, rien n'est relu à échéance : le pilote dort tant
    // que personne ne l'appelle et que la carte ne change pas.
    let interrupts = driver.as_ref().is_some_and(|driver| driver.card.interrupts);
    // Une génération tirée de l'horloge : relancé, le pilote en a une
    // autre, et le compositeur reprend l'image.
    let mut server = Server::new(
        driver.as_ref().and_then(Driver::mode),
        CAP_SCANOUT | CAP_CURSOR,
    )
    .starting_at(clock_now(0).unwrap_or(1));
    // Le moteur de rendu : celui que le manifeste du pilote nomme
    // (`endpoint:<nom>`), connu avant tout message. Son étiquette est son
    // indice de service, posée par `init` ; lui seul parle le protocole de
    // l'accélération, et il ne parle que celui-là. Le pilote ne se sert
    // jamais du point d'appel reçu : seul le nom compte.
    // Plusieurs noms : le manifeste ne dit pas lequel, l'accélération est
    // fermée à tous.
    let named = || {
        block.grants().iter().filter_map(|grant| match grant.cap {
            Cap::Endpoint(index) => Some(u64::from(index)),
            _ => None,
        })
    };
    let renderer = wire_accel::sole_renderer(named());
    let (window, capsets) = driver.as_ref().map_or((0, 0), |driver| {
        (
            driver.card.window.map_or(0, |window| window.bytes),
            driver.card.capsets,
        )
    });
    // Sans ce fil, aucune plage confiée ne reviendrait : l'écran seulement.
    let window = if window != 0 && capsets != 0 && !recall::start() {
        say(b"gpu: no thread to take blobs back: 2D only\n");
        0
    } else {
        window
    };
    let mut accel = Accel {
        server: wire_accel::Server::new(renderer, window, capsets, wire_accel::SESSION),
        lifeline: None,
        next_sweep: 0,
        lent: [None; wire_accel::MAX_BLOBS],
        offered: window != 0 && capsets != 0,
        opens: wire_accel::opening(
            basalte_manifest::StartWord::decode(word).restarts,
            clock_now(0).unwrap_or(0),
        ),
        prepares: Ahead::IDLE,
        greeted: false,
        told: Told::default(),
    };
    if accel.offered {
        say(if renderer.is_some() {
            b"gpu: acceleration kept for the renderer the manifest names\n" as &[u8]
        } else if named().next().is_some() {
            b"gpu: several renderers named by the manifest, acceleration closed to all\n"
        } else {
            b"gpu: no renderer named by the manifest, acceleration closed to all\n"
        });
        if basalte_manifest::StartWord::decode(word).restarts != 0 {
            Line::new()
                .text(b"gpu: started again, acceleration rests for ")
                .decimal(wire_accel::REST_NS / 1_000_000_000)
                .text(b" s")
                .say();
        }
    }
    let mut next_check = 0_u64;
    #[cfg(feature = "essai-reveils")]
    let mut next_report = clock_now(0).unwrap_or(0).saturating_add(wakes::WINDOW_NS);
    #[cfg(feature = "essai-mort")]
    let mut death = death::Death {
        restarted: basalte_manifest::StartWord::decode(word).restarts != 0,
        presents: 0,
    };

    loop {
        let now = clock_now(0).unwrap_or(0);
        accel.sweep(now);
        if let Some(driver) = driver.as_mut()
            && accel.pump(driver, now).is_err()
        {
            fail(b"card broken", EXIT_CARD);
        }
        accel.tell();
        if let Some(driver) = driver.as_mut()
            && accel.prepare(driver, now).is_err()
        {
            fail(b"card broken", EXIT_CARD);
        }
        if !interrupts && now >= next_check {
            next_check = now.saturating_add(EVENTS_NS);
            follow(driver.as_mut(), &mut server, &mut buffer);
        }
        let deadline = if driver.is_some() && !interrupts {
            next_check
        } else {
            u64::MAX
        };
        // Une interruption arrivée pendant les lots de l'accélération n'a
        // réveillé personne : peut-être un changement de définition. La
        // relecture faite, un tour de plus, sans dormir : ses lots ont pu
        // prendre la réponse que l'accélération attend.
        let relieved = interrupts
            && irq::relieve(|| follow(driver.as_mut(), &mut server, &mut buffer)).is_some();
        let deadline = if relieved { now } else { deadline };
        // Ce que laisse l'échange avec le gestionnaire que fait un changement
        // de définition, juste avant la réception.
        #[cfg(feature = "essai-echange")]
        buffer.accept(0);
        let card = driver.as_ref().map(|driver| &driver.card);
        let deadline = deadline.min(accel.wake(card, now, interrupts));
        #[cfg(feature = "essai-reveils")]
        let deadline = {
            if now >= next_report {
                wakes::report();
                next_report = now.saturating_add(wakes::WINDOW_NS);
            }
            deadline.min(next_report)
        };
        // Une poignée au plus : le témoin de vie d'un « bonjour ». Toute
        // autre est refermée sitôt reçue. Dit ici, au dernier moment : un
        // échange avec un autre service, plus haut, n'en accepte aucune.
        buffer.accept(1);
        let message = match receive(endpoint, deadline) {
            Ok(message) if message.info & INFO_NOTIFICATION != 0 => {
                // Le second fil : une interruption hors d'un lot, peut-être
                // un changement de définition.
                count(Wake::Interrupt);
                let _ = irq::take();
                settle(driver.as_mut(), &mut server, &mut buffer);
                continue;
            }
            Ok(message) => {
                count(Wake::Call);
                accel.put_off();
                message
            }
            Err(SysError::TimedOut | SysError::WouldBlock) => {
                count(Wake::Timer);
                continue;
            }
            Err(_) => fail(b"receive", EXIT_KERNEL),
        };
        let call = Call::from_info(message.label, message.info, message.words);
        let mut handle = (call.handles != 0).then(|| buffer.received());
        let route = wire_accel::route(named(), call.caller, call.label);
        if route != wire_accel::Route::Display {
            if route == wire_accel::Route::Accel {
                let card = driver.as_mut().map(|driver| &mut driver.card);
                if accel.serve(card, &mut buffer, &call, &mut handle).is_err() {
                    fail(b"card broken", EXIT_CARD);
                }
            } else {
                // Le moteur de rendu demande l'écran, ou un autre demande
                // l'accélération : refusé avant toute lecture.
                let words = if call.label == wire_accel::LABEL {
                    wire_accel::status(wire_accel::STATUS_DENIED)
                } else {
                    gpu::status(gpu::STATUS_DENIED)
                };
                let _ = reply(message_info(0, 0, call.label, false), words);
                accel.denied();
            }
            if let Some(handle) = handle {
                let _ = handle_close(handle);
            }
            continue;
        }
        if let Some(handle) = handle.take() {
            let _ = handle_close(handle);
        }
        #[cfg(feature = "essai-mort")]
        death.check(&call);
        let words = match driver.as_mut() {
            Some(driver) => match serve(&mut server, driver, &mut buffer, &call, |resource| {
                accel.server.showable(resource)
            }) {
                Ok(words) => words,
                Err(_) => {
                    let _ = reply(
                        message_info(0, 0, gpu::LABEL, false),
                        gpu::status(gpu::STATUS_DEVICE),
                    );
                    fail(b"card broken", EXIT_CARD)
                }
            },
            None => match server.decide(&call) {
                Action::Reply(words) => words,
                _ => gpu::status(gpu::STATUS_DEVICE),
            },
        };
        if words != [u64::MAX; 4] {
            // Un appelant mort entre-temps n'attend plus de réponse.
            let _ = reply(message_info(0, 0, gpu::LABEL, false), words);
        }
        if driver.as_mut().is_some_and(|driver| driver.card.broken()) {
            fail(b"card broken", EXIT_CARD);
        }
        // Une interruption arrivée pendant les lots de cet appel n'a pas
        // réveillé le fil principal : peut-être un changement de
        // définition. Les retours des lots sonnent aussi (rien ne les
        // distingue sans relire) : la configuration est relue après tout
        // appel qui a fait des lots, sans réveil de plus (m-C).
        if interrupts && irq::take() {
            settle(driver.as_mut(), &mut server, &mut buffer);
        }
    }
}
