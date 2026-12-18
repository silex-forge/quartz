// SPDX-License-Identifier: BSD-3-Clause
// Portage de core.c, mac.c et phy.c du pilote rtw89 de Linux
// (rtw89_core_start, la fin de rtw89_mac_init, rtw89_fw_h2c_set_ofld_cfg,
// rtw89_phy_dm_init dans sa partie utile à la réception), sous
// « GPL-2.0 OR BSD-3-Clause », pris ici sous BSD-3-Clause.
// Copyright(c) 2019-2026 Realtek Corporation
//! De la fin du téléchargement à une carte qui écoute : MAC, bande de
//! base et radio réglées dans l'ordre de `rtw89_core_start`, canal 1.

use crate::channel::{Band, Channel, Efuse};
use crate::elements::{
    self, Pairs, RTW89_FW_ELEMENT_ID_BB_GAIN, RTW89_FW_ELEMENT_ID_BB_REG,
    RTW89_FW_ELEMENT_ID_RADIO_A, RTW89_FW_ELEMENT_ID_RF_NCTL,
};
use crate::gain::Gains;
use crate::h2c;
use crate::phy::{self, RfPages};
use crate::sch::{self, Mailbox};
use crate::station::{Buffer, Link};
use crate::txpwr::{self, Power, Trim};
use crate::{Dma, Error, Host, efuse, firmware, mac_init};

/// `H2C_FUNC_OFLD_CFG` (fw.h:4848) et son contenu fixe (fw.c:5717).
const FUNC_OFLD_CFG: u8 = 0x14;
const OFLD_CFG: [u8; 8] = [0x09, 0x00, 0x00, 0x00, 0x5E, 0x00, 0x00, 0x00];
/// Canal réglé à l'ouverture, avant tout balayage.
const FIRST_CHANNEL: u8 = 1;

/// Une table du fichier du micrologiciel.
fn table(file: &[u8], start: usize, id: u32) -> Result<Pairs<'_>, Error> {
    elements::find(file, start, id, 0)
        .map(|table| table.pairs())
        .ok_or(Error::Unsupported)
}

/// L'étape de [`start`] qui a échoué, et pourquoi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Failed {
    /// Nom de l'étape, en anglais comme le journal.
    pub step: &'static str,
    /// L'erreur rendue.
    pub error: Error,
}

/// Ce que [`start`] laisse savoir d'une ouverture réussie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Started {
    /// Les calibrations RF de l'initialisation : une erreur dit qu'une
    /// d'elles n'a pas fini à temps, les autres ayant été faites.
    pub calibration: Result<(), Error>,
    /// Les gains lus dans les tables, que chaque changement de canal
    /// reprend.
    pub gains: Gains,
    /// Les réglages de l'efuse pour la bande de base.
    pub efuse: Efuse,
    /// La boîte aux lettres des registres de commande du micrologiciel.
    pub mailbox: Mailbox,
}

/// Règle la radio sur `channel`, ordonnanceur d'émission arrêté puis
/// repris, et la puissance d'émission du canal (`rtw89_set_channel`),
/// une fois [`start`] réussi.
///
/// # Errors
///
/// Celles de [`sch::set_channel`].
pub fn tune<H: Host>(
    dev: &mut H,
    started: &mut Started,
    power: Option<&Power<'_>>,
    chan: &Channel,
) -> Result<(), Error> {
    sch::set_channel(
        dev,
        Some(&mut started.mailbox),
        &started.gains,
        &started.efuse,
        power,
        chan,
    )
}

/// Nomme l'étape d'une erreur.
fn at<T>(step: &'static str, result: Result<T, Error>) -> Result<T, Failed> {
    result.map_err(|error| Failed { step, error })
}

/// Met la carte en écoute, le micrologiciel en marche
/// ([`crate::fwdl::boot`]) : fin de `rtw89_mac_init` (bande de base et
/// radio allumées, MAC et DMA, configuration du délestage), tables BB et
/// RF tirées de `file` (le fichier entier du micrologiciel), coexistence
/// qui donne l'antenne au Wi-Fi, quartz réglé par l'efuse (`info`),
/// commutateur d'antenne, chemins de
/// réception, rapports PPDU et canal 1. Les calibrations RF de
/// l'initialisation ([`crate::rfk::init`]) sont faites ; une calibration
/// en retard ne l'arrête pas, comme dans Linux, mais est rendue dans
/// [`Started`]. Celles de chaque canal (`rfk_channel`) ne le sont pas.
///
/// # Errors
///
/// L'étape et son erreur : [`Error::Unsupported`] si le fichier ne porte
/// pas les tables, sinon celles des étapes, dans l'ordre.
pub fn start<D: Host + Dma>(
    dev: &mut D,
    link: &mut Link,
    buffer: &mut Buffer,
    file: &[u8],
    info: &efuse::Info,
    cv: u8,
) -> Result<Started, Failed> {
    let rfe = info.rfe_type;
    let start = at("tables", firmware::elements_start(file))?;
    let start = at("tables", start.ok_or(Error::Unsupported))?;
    let bb_reg = at("tables", table(file, start, RTW89_FW_ELEMENT_ID_BB_REG))?;
    let bb_gain = at("tables", table(file, start, RTW89_FW_ELEMENT_ID_BB_GAIN))?;
    let radio_a = at("tables", table(file, start, RTW89_FW_ELEMENT_ID_RADIO_A))?;
    let nctl = at("tables", table(file, start, RTW89_FW_ELEMENT_ID_RF_NCTL))?;

    // rtw89_mac_init, après rtw89_mac_partial_init.
    at("bb rf enable", phy::enable_bb_rf(dev))?;
    at("mac init", mac_init::init(dev))?;
    at(
        "offload config",
        link.command(
            dev,
            buffer,
            (h2c::CL_FW_OFLD, FUNC_OFLD_CFG),
            &OFLD_CFG,
            |_| {},
        )
        // Linux n'en lit pas le code de retour.
        .map(drop),
    )?;

    // rtw89_core_start.
    at("bb rf reset", phy::reset_bb_rf(dev))?;
    let gains = at("bb tables", phy::init_bb(dev, bb_reg, bb_gain, rfe, cv))?;
    let mut pages = RfPages::new();
    at("rf table", phy::init_rf(dev, radio_a, rfe, cv, &mut pages))?;
    for page in pages.h2c() {
        at(
            "rf pages",
            link.send(dev, (page.cat, page.class, page.func), page.payload, false),
        )?;
    }
    at("coexistence", mac_init::coex_wifi(dev))?;

    // rtw89_phy_dm_init, ce qui touche la réception.
    let mut efuse = Efuse::default();
    at("bb sethw", phy::bb_sethw(dev, &mut efuse))?;
    at("crystal", phy::cfo_init(dev, info.xtal_cap))?;
    phy::antdiv_init(dev, rfe);
    phy::rfe_gpio(dev, rfe);
    at("nctl", phy::init_nctl(dev, nctl, rfe, cv))?;
    let calibration = crate::rfk::init(dev);
    at("power control", txpwr::ctrl_init(dev))?;
    let trim = at("power trim", Trim::read(dev))?;
    at("power trim", txpwr::power_trim(dev, &trim))?;
    let first = at("channel", Channel::new(FIRST_CHANNEL, Band::Band2G))?;
    phy::cfg_txrx_path(dev, &efuse, first.subband());

    at("ppdu status", mac_init::ppdu_status(dev))?;
    at("rx filter", mac_init::rx_filter(dev, false))?;
    let mut mailbox = Mailbox::new();
    let power = Power::new(file, rfe, info.country).ok();
    at(
        "channel",
        sch::set_channel(
            dev,
            Some(&mut mailbox),
            &gains,
            &efuse,
            power.as_ref(),
            &first,
        ),
    )?;
    Ok(Started {
        calibration,
        gains,
        efuse,
        mailbox,
    })
}
