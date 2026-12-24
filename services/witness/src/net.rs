//! Le témoin, client de la carte réseau : il tient le point d'appel du
//! pilote virtio-net (protocole des trames).
//!
//! Il décrit la carte, lui confie une fenêtre d'une page, puis demande à
//! la passerelle de l'émulateur (10.0.2.2) son adresse Ethernet par une
//! requête ARP, jusqu'à recevoir la réponse : une trame est partie, une
//! autre est revenue, à travers le pilote et la carte.

use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, clock_now, handle_close, memory_create, notification_create, wait,
};
use quartz_rt::block::BlockLink;
use quartz_rt::device::{PAGE, Region};
use quartz_rt::{Buffer, Line, REGISTRY_TIMEOUT_NS, Say, ScreenLink, say};
use quartz_wire::discreet::Masked;
use quartz_wire::frames::{Client, Error as FrameError, RECEIVE_OFFSET, SEND_OFFSET, WINDOW_BYTES};
use quartz_wire::registry::{self, Claim, Error, Interrupt, STATUS_DENIED, What};

use crate::fail;

const WINDOW_VA: u64 = 346 << 30;
/// Adresse IPv4 que le témoin prend, et celle de la passerelle de
/// l'émulateur.
const OWN_IP: [u8; 4] = [10, 0, 2, 15];
const GATEWAY_IP: [u8; 4] = [10, 0, 2, 2];
/// Requêtes envoyées au plus, une par demi-seconde.
const TRIES: u32 = 10;
const PAUSE_NS: u64 = 50_000_000;
const POLLS_PER_TRY: u32 = 10;

/// L'adresse que le scénario donne à la carte : le journal n'en montre que
/// la moitié, le témoin juge l'autre.
const CARD: [u8; 6] = [0x52, 0x54, 0x00, 0x12, 0x34, 0x56];

/// Une requête ARP de `mac` pour la passerelle.
fn request(mac: [u8; 6]) -> [u8; 42] {
    let mut frame = [0_u8; 42];
    let parts: [&[u8]; 7] = [
        &[0xFF; 6],
        &mac,
        &[0x08, 0x06, 0, 1, 0x08, 0, 6, 4, 0, 1],
        &mac,
        &OWN_IP,
        &[0; 6],
        &GATEWAY_IP,
    ];
    let mut at = 0_usize;
    for part in parts {
        if let Some(target) = frame.get_mut(at..at.saturating_add(part.len())) {
            target.copy_from_slice(part);
        }
        at = at.saturating_add(part.len());
    }
    frame
}

/// L'adresse de la passerelle, si `frame` est sa réponse ARP.
fn answer(frame: &[u8]) -> Option<[u8; 6]> {
    let is_reply = frame.get(12..14) == Some(&[0x08, 0x06])
        && frame.get(20..22) == Some(&[0, 2])
        && frame.get(28..32) == Some(&GATEWAY_IP);
    let sender = frame.get(22..28)?;
    is_reply.then(|| {
        let mut mac = [0; 6];
        mac.copy_from_slice(sender);
        mac
    })
}

/// Le droit d'une puce Ethernet absente de la machine (`endpoint`, point
/// d'appel vers le gestionnaire au droit `registry:0x02020000`, que la
/// table du gestionnaire restreint à `10ec:8168`) : ni la carte
/// virtio-net (1af4:1041), ni l'e1000e de la machine (8086:10d3), de la
/// même classe mais d'autres fabricants, ne lui sont confiées. Elles ne
/// comptent pas dans ses rangs, et rien ne se prend d'elles.
pub fn foreign_chip(endpoint: u64, buffer: &mut Buffer) {
    let mut link = ScreenLink {
        endpoint,
        buffer,
        timeout: Some(REGISTRY_TIMEOUT_NS),
    };
    for rank in 0..2 {
        if registry::claim(&mut link, 0x02_00_00, rank, 1) != Ok(None) {
            fail(b"registry gave a card of another maker");
        }
    }
    let denied = Err(Error::Refused(STATUS_DENIED));
    for address in 0..=0xFF {
        let forged = Claim {
            address,
            interrupt: Interrupt::MsiX,
            registers: 0x4000,
            dma_pages: 1,
        };
        for what in [What::Registers, What::Dma, What::Interrupt] {
            if registry::take(&mut link, &forged, what).map(|_| ()) != denied {
                fail(b"registry gave a function of another maker");
            }
        }
    }
    say(b"witness: registry gives no card of another maker\n");
}

/// Pilotes perdus que le témoin supporte : le scénario `reseau-mort` tue
/// le pilote une fois, à la première trame.
const LOSSES: u32 = 1;
/// Pause avant de rouvrir la carte d'un pilote perdu : le superviseur le
/// relance.
const REOPEN_NS: u64 = 500_000_000;

/// Pourquoi un essai de la carte n'a pas abouti.
enum Lost {
    /// Le pilote est parti pendant un appel (`reseau-mort`).
    Driver,
}

/// Demande l'adresse de la passerelle à travers la carte de `endpoint`.
/// Un pilote perdu pendant un appel est attendu, puis la carte rouverte :
/// une fois au plus.
pub fn check(endpoint: u64, buffer: &mut Buffer) {
    for _ in 0..=LOSSES {
        match attempt(endpoint, buffer) {
            Ok(()) => return,
            Err(Lost::Driver) => {
                say(b"witness: network driver lost, opening the card again\n");
                if let Ok(notification) = notification_create() {
                    let now = clock_now(0).unwrap_or(0);
                    let _ = wait(notification, now.saturating_add(REOPEN_NS));
                }
            }
        }
    }
    fail(b"network driver lost too often");
}

fn attempt(endpoint: u64, buffer: &mut Buffer) -> Result<(), Lost> {
    let mut link = BlockLink {
        endpoint,
        buffer,
        timeout: None,
    };
    let Ok(mut client) = Client::open(&mut link) else {
        fail(b"network card not described")
    };
    let mac = client.mac();
    Line::new()
        .text(b"witness: network card ")
        .address(Masked::of(mac))
        .text(if mac == CARD {
            b", the scenario's"
        } else {
            b""
        })
        .text(if client.link_up() {
            b", link up" as &[u8]
        } else {
            b", link down"
        })
        .say();
    let Ok(memory) = memory_create(WINDOW_BYTES / PAGE) else {
        fail(b"network window")
    };
    let Ok(window) = Region::map(
        memory,
        WINDOW_VA,
        WINDOW_BYTES / PAGE,
        ACCESS_READ | ACCESS_WRITE,
    ) else {
        fail(b"network window not mapped")
    };
    let lost = |window: Region| {
        window.unmap();
        let _ = handle_close(memory);
        Err(Lost::Driver)
    };
    if client.attach(&mut link, memory, WINDOW_BYTES).is_err() {
        fail(b"network window refused");
    }
    let Ok(notification) = notification_create() else {
        fail(b"notification")
    };
    let mut frame = [0_u8; 1514];
    for _ in 0..TRIES {
        let sent = request(mac);
        if !window.store(SEND_OFFSET, &sent) {
            fail(b"network send");
        }
        match client.send(&mut link, 42) {
            Ok(true) => {}
            Err(FrameError::Link(_)) => return lost(window),
            _ => fail(b"network send"),
        }
        for _ in 0..POLLS_PER_TRY {
            while let Ok(Some((len, _))) = client.receive(&mut link) {
                let got = frame.get_mut(..len).unwrap_or(&mut []);
                if !window.load(RECEIVE_OFFSET, got) {
                    fail(b"network receive");
                }
                if let Some(gateway) = answer(got) {
                    Line::new()
                        .text(b"witness: network ARP answered by ")
                        .address(Masked::of(gateway))
                        .say();
                    return Ok(());
                }
            }
            let now = clock_now(0).unwrap_or(0);
            let _ = wait(notification, now.saturating_add(PAUSE_NS));
        }
    }
    fail(b"network: no ARP answer");
}
