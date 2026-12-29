//! Le demandeur hostile du scénario `igd-demandes` : un pilote qui tient sa carte et
//! demande sans cesse, tour à tour, ce qui coûte au gestionnaire : prendre ses
//! registres, prendre sa mémoire DMA, se faire couper le bus, faire épingler la plus
//! grande image admise. Ce que le tiers attend pendant ce temps se lit chez lui.

use basalte_sys::{clock_now, handle_close, memory_create};
use quartz_rt::device::PAGE;
use quartz_rt::{Buffer, Line, Say, ScreenLink, pause};
use quartz_wire::registry::{self, Claim, Error, STATUS_BUSY, What};

use super::fail;

/// Marque lue dans l'image de démarrage : cette construction n'est pas livrable.
#[used]
static TEST_BUILD: [u8; 44] = *b"QUARTZ-TEST-BUILD: inventory essai-demandes\n";

/// La carte virtio-gpu de QEMU : la seule classe dont le gestionnaire épingle la mémoire.
pub const CLASS: u32 = 0x03_80_00;
/// Entre deux séries de demandes, rien : le tiers est seul. Une série finit dès le début
/// d'une fenêtre, donc la première de la suivante s'y tient, avec plusieurs secondes de
/// marge.
const REST_NS: u64 = 3_000_000_000;
/// Une série dure au moins cela : plusieurs périodes d'une seconde du tiers y tiennent
/// entières, que la fenêtre se rouvre tôt ou tard.
const PHASE_NS: u64 = 5_000_000_000;
/// Et au plus cela, trois fenêtres : au-delà, une demande n'est plus jamais servie.
const PHASE_MAX_NS: u64 = 30_000_000_000;

fn now() -> u64 {
    clock_now(0).unwrap_or_else(|_| fail(b"clock"))
}

/// Ce que donne une demande : l'état du refus, ou rien.
type Answer = Result<(), u64>;

/// Une demande répétée, et ce qui en a été servi.
struct Demand<'a> {
    name: &'static [u8],
    ask: &'a mut dyn FnMut(&mut ScreenLink<'_>) -> Answer,
}

/// Le compte d'une demande.
#[derive(Clone, Copy, Default)]
struct Count {
    /// Servies depuis le dernier refus ; quand la première a été demandée, puis servie.
    row: u64,
    first: (u64, u64),
    served: u64,
    refused: u64,
    longest: u64,
    total: u64,
    /// Une série entière a suivi un refus : elle a commencé dans une nouvelle fenêtre.
    renewed: bool,
}

/// Répète tour à tour les `demands`, pendant [`PHASE_NS`] au moins, jusqu'à ce que chacune
/// ait été refusée ([`STATUS_BUSY`]), servie de nouveau, puis encore refusée : la dernière
/// série de chacune est entière. S'arrête en faute à [`PHASE_MAX_NS`]. Dit chaque série,
/// puis le compte de la phase `name` et ce que les servies ont duré, vu d'ici.
fn insist<const N: usize>(
    link: &mut ScreenLink<'_>,
    name: &'static [u8],
    mut demands: [Demand<'_>; N],
) {
    let _ = pause(REST_NS);
    let start = now();
    let (mut last, mut counts) = (start, [Count::default(); N]);
    while last.saturating_sub(start) < PHASE_NS
        || counts.iter().any(|count| !count.renewed || count.row != 0)
    {
        if last.saturating_sub(start) > PHASE_MAX_NS {
            fail(b"demand never served again (trial)");
        }
        for (demand, count) in demands.iter_mut().zip(&mut counts) {
            let answer = (demand.ask)(link);
            let answered = now();
            let asked = core::mem::replace(&mut last, answered);
            let took = answered.saturating_sub(asked);
            match answer {
                Ok(()) => {
                    if count.row == 0 {
                        count.first = (asked, answered);
                    }
                    count.served = count.served.saturating_add(1);
                    count.row = count.row.saturating_add(1);
                    count.longest = took.max(count.longest);
                    count.total = took.saturating_add(count.total);
                }
                Err(STATUS_BUSY) => {
                    if count.row != 0 {
                        row(name, demand.name, count);
                        count.renewed = count.refused != 0;
                    }
                    count.row = 0;
                    count.refused = count.refused.saturating_add(1);
                }
                Err(_) => fail(b"demand (trial)"),
            }
        }
    }
    Line::new()
        .text(b"demands: ")
        .text(name)
        .text(b" from ")
        .decimal(start / 1_000)
        .text(b" to ")
        .decimal(last / 1_000)
        .text(b" us")
        .say();
    for (demand, count) in demands.iter().zip(&counts) {
        Line::new()
            .text(b"demands: ")
            .text(name)
            .text(b", ")
            .text(demand.name)
            .text(b": ")
            .decimal(count.served)
            .text(b" served, ")
            .decimal(count.refused)
            .text(b" refused, ")
            .decimal(count.longest / 1_000)
            .text(b" us at most, ")
            .decimal(count.total.checked_div(count.served).unwrap_or(0) / 1_000)
            .text(b" us each")
            .say();
    }
}

/// Une série entière, jusqu'au refus ; quand la première a été demandée, puis servie.
fn row(phase: &'static [u8], name: &'static [u8], count: &Count) {
    Line::new()
        .text(b"demands: ")
        .text(phase)
        .text(b", ")
        .text(name)
        .text(b": row of ")
        .decimal(count.row)
        .text(b", first from ")
        .decimal(count.first.0 / 1_000)
        .text(b" to ")
        .decimal(count.first.1 / 1_000)
        .text(b" us")
        .say();
}

/// L'état d'un refus ; tout autre échec n'est pas du protocole.
fn state<T, E>(answer: Result<T, Error<E>>) -> Result<T, u64> {
    answer.map_err(|error| match error {
        Error::Refused(state) => state,
        Error::Link(_) | Error::Malformed => u64::MAX,
    })
}

/// Réclame la carte, demande sans cesse chaque chose, et vérifie qu'il la tient encore.
pub fn run(manager: u64, buffer: &mut Buffer) -> ! {
    let mut link = ScreenLink {
        endpoint: manager,
        buffer,
        timeout: None,
    };
    let pages = registry::DMA_PAGES_MAX;
    let asked = now();
    let claim: Claim = match registry::claim(&mut link, CLASS, 0, pages) {
        Ok(Some(claim)) => claim,
        _ => fail(b"no virtio display card (trial)"),
    };
    // Elle compte, et ouvre la première fenêtre.
    let count = Count {
        row: 1,
        first: (asked, now()),
        ..Count::default()
    };
    row(b"start", b"claim", &count);
    // Une carte virtio, et aucune autre : jamais une vraie carte d'affichage.
    if !matches!(registry::virtio(&mut link, &claim), Ok(Some(_))) {
        fail(b"not a virtio card (trial)");
    }
    let Ok(image) = memory_create(registry::PIN_PAGES_MAX) else {
        fail(b"image (trial)")
    };
    let take = |link: &mut ScreenLink<'_>, what| {
        state(registry::take(link, &claim, what)).map(|handle| {
            let _ = handle_close(handle);
        })
    };
    let mut registers = |link: &mut ScreenLink<'_>| take(link, What::Registers);
    let mut dma = |link: &mut ScreenLink<'_>| take(link, What::Dma);
    // Les deux sortes de prises, tour à tour : un seul compte.
    let mut turn = false;
    let mut both = |link: &mut ScreenLink<'_>| {
        turn = !turn;
        take(link, if turn { What::Registers } else { What::Dma })
    };
    let mut quiesce = |link: &mut ScreenLink<'_>| state(registry::quiesce(link, &claim));
    let mut pin = |link: &mut ScreenLink<'_>| {
        let bytes = registry::PIN_PAGES_MAX.saturating_mul(PAGE);
        state(registry::pin(link, &claim, 0, image, bytes))
    };
    let mut again = |link: &mut ScreenLink<'_>| {
        state(registry::claim(link, CLASS, 0, pages)).and_then(|card| {
            // La même carte, ou rien ne va plus.
            (card == Some(claim)).then_some(()).ok_or(u64::MAX)
        })
    };
    for (name, ask) in [
        (
            b"registers" as &[u8],
            &mut registers as &mut dyn FnMut(&mut ScreenLink<'_>) -> Answer,
        ),
        (b"dma", &mut dma),
        (b"both", &mut both),
        (b"quiesce", &mut quiesce),
        (b"pin", &mut pin),
    ] {
        insist(&mut link, b"alone", [Demand { name, ask }]);
    }
    let all = [
        Demand {
            name: b"claim",
            ask: &mut again,
        },
        Demand {
            name: b"dma",
            ask: &mut dma,
        },
        Demand {
            name: b"quiesce",
            ask: &mut quiesce,
        },
        Demand {
            name: b"pin",
            ask: &mut pin,
        },
    ];
    insist(&mut link, b"together", all);
    if !matches!(registry::virtio(&mut link, &claim), Ok(Some(_))) {
        fail(b"card lost (trial)");
    }
    Line::new().text(b"demands: over, card still held").say();
    loop {
        let _ = pause(REST_NS);
    }
}
