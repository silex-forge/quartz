// SPDX-License-Identifier: BSD-3-Clause
// Copyright(c) 2019-2026 Realtek Corporation
// Porté de rtw8851b.c (rtw8851b_pwr_on_func, rtw8851b_pwr_off_func,
// rtw8851b_patch_swr_pfm2pwm) et de mac.c (rtw89_mac_pwr_on,
// rtw89_mac_power_switch, rtw89_mac_reset_pwr_state_ax,
// rtw89_mac_update_scoreboard).
//! Alimentation de la MAC : état, allumage, extinction.
//!
//! L'extinction est celle que Linux fait en retirant la carte : la puce
//! est laissée comme le pilote `rtw89` de l'hôte s'attend à la trouver.

use crate::regs::{
    AFC_AFEDIG, APFM_OFFMAC, APFM_SWLPS, EN_WLON, FEN_BB_GLB_RSTN, FEN_BBRSTB, FPWMDELAY,
    IC_PWR_STATE, LPSOP_ASWRM, LPSOP_DSWRM, MAC_AX_NOTIFY_PWR_MAJOR, SCOREBOARD, SOP_ASWRM,
    SOP_PWMM_DSWR, SPSANA_ON_CTRL1, SPSLDO_ON_CTRL1, SW_LPS_OPTION, SYS_FUNC_EN, SYS_PW_CTRL,
    WLAN_XTAL_SI_CONFIG, WLLPS_CTRL, WLMAC_PWR_STE_MASK, WLRF_CTRL, XTAL_SI_ADDR_NOT_CHK,
    XTAL_SI_ANAPAR_WL, XTAL_SI_OFF_EI, XTAL_SI_OFF_WEI, XTAL_SI_PON_EI, XTAL_SI_PON_WEI,
    XTAL_SI_RF00, XTAL_SI_RFC2RF, XTAL_SI_SRAM2RFC, XTAL_SI_WL_RFC_S0,
};
use crate::{Chip, Error, Host, efuse, field, read32, xtal};

/// Octet de la version dans l'efuse, et sa valeur vierge.
const EF_FV_OFSET: u32 = 0x5EA;
const EF_CV_INV: u8 = 0xF;

/// Version de la première découpe de la puce (`CHIP_CAV`).
pub const CHIP_CAV: u8 = 0;
/// Intervalle entre deux lectures d'un bit d'alimentation.
const POLL_US: u32 = 1000;
/// Lectures permises : 20 ms en tout.
const POLLS: u32 = 20;

/// État d'alimentation de la MAC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Éteinte.
    Off,
    /// Allumée.
    On,
    /// Un autre état (économie d'énergie), avec sa valeur.
    Other(u8),
}

/// Lit l'état d'alimentation de la MAC.
///
/// # Errors
///
/// [`Error::Absent`] sans carte.
pub fn state<H: Host>(host: &mut H) -> Result<State, Error> {
    let value = read32(host, IC_PWR_STATE)?;
    Ok(match field(value, WLMAC_PWR_STE_MASK) {
        0 => State::Off,
        1 => State::On,
        other => State::Other(other),
    })
}

fn set32<H: Host>(host: &mut H, register: u32, bits: u32) -> Result<(), Error> {
    let value = read32(host, register)?;
    host.write32(register, value | bits);
    Ok(())
}

fn clear32<H: Host>(host: &mut H, register: u32, bits: u32) -> Result<(), Error> {
    let value = read32(host, register)?;
    host.write32(register, value & !bits);
    Ok(())
}

fn clear8<H: Host>(host: &mut H, register: u32, bits: u8) {
    let value = host.read8(register);
    host.write8(register, value & !bits);
}

/// Attend que les bits `bits` de `register` retombent.
fn wait_clear<H: Host>(host: &mut H, register: u32, bits: u32) -> Result<(), Error> {
    for _ in 0..=POLLS {
        if read32(host, register)? & bits == 0 {
            return Ok(());
        }
        host.pause(POLL_US);
    }
    Err(Error::Timeout)
}

/// Éteint la MAC (`rtw89_mac_power_switch(false)` avec
/// `rtw8851b_pwr_off_func`, carte PCIe).
///
/// # Errors
///
/// [`Error::Timeout`] si le bus du quartz se tait ou si la MAC ne
/// s'éteint pas en 20 ms ; [`Error::Absent`] sans carte.
pub fn off<H: Host>(host: &mut H, chip: Chip) -> Result<(), Error> {
    let anapar =
        |host: &mut H, value: u8, mask: u8| xtal::write(host, XTAL_SI_ANAPAR_WL, value, mask);
    anapar(host, XTAL_SI_RFC2RF, XTAL_SI_RFC2RF)?;
    anapar(host, 0, XTAL_SI_OFF_EI)?;
    anapar(host, 0, XTAL_SI_OFF_WEI)?;
    xtal::write(host, XTAL_SI_WL_RFC_S0, 0, XTAL_SI_RF00)?;
    anapar(host, XTAL_SI_SRAM2RFC, XTAL_SI_SRAM2RFC)?;
    anapar(host, 0, XTAL_SI_PON_EI)?;
    anapar(host, 0, XTAL_SI_PON_WEI)?;

    set32(host, WLAN_XTAL_SI_CONFIG, XTAL_SI_ADDR_NOT_CHK)?;
    set32(host, SYS_PW_CTRL, EN_WLON)?;
    clear32(host, WLRF_CTRL, AFC_AFEDIG)?;
    clear8(host, SYS_FUNC_EN, FEN_BB_GLB_RSTN | FEN_BBRSTB);

    set32(host, SYS_PW_CTRL, APFM_OFFMAC)?;
    wait_clear(host, SYS_PW_CTRL, APFM_OFFMAC)?;

    host.write32(WLLPS_CTRL, SW_LPS_OPTION);
    if chip.cv == CHIP_CAV {
        // rtw8851b_patch_swr_pfm2pwm
        set32(host, SYS_PW_CTRL, SOP_PWMM_DSWR)?;
        set32(host, SYS_PW_CTRL, SOP_ASWRM)?;
        set32(host, WLLPS_CTRL, LPSOP_DSWRM)?;
        set32(host, WLLPS_CTRL, LPSOP_ASWRM)?;
    } else {
        set32(host, SPSLDO_ON_CTRL1, FPWMDELAY)?;
        set32(host, SPSANA_ON_CTRL1, FPWMDELAY)?;
    }
    set32(host, SYS_PW_CTRL, APFM_SWLPS)?;
    // Tableau partagé avec le Bluetooth : l'octet haut dit l'état.
    host.write8(SCOREBOARD.saturating_add(3), MAC_AX_NOTIFY_PWR_MAJOR);
    Ok(())
}

/// Attend que les bits `bits` de `register` montent.
fn wait_set<H: Host>(host: &mut H, register: u32, bits: u32) -> Result<(), Error> {
    for _ in 0..=POLLS {
        if read32(host, register)? & bits == bits {
            return Ok(());
        }
        host.pause(POLL_US);
    }
    Err(Error::Timeout)
}

fn set8<H: Host>(host: &mut H, register: u32, bits: u8) {
    let value = host.read8(register);
    host.write8(register, value | bits);
}

/// `rtw8851b_pwr_on_func`, carte PCIe.
fn on_func<H: Host>(host: &mut H, chip: Chip) -> Result<Chip, Error> {
    use crate::regs as r;
    clear32(host, SYS_PW_CTRL, r::AFSM_WLSUS_EN | r::AFSM_PCIE_SUS_EN)?;
    set32(host, SYS_PW_CTRL, r::DIS_WLBT_PDNSUSEN_SOPC)?;
    set32(host, WLLPS_CTRL, r::DIS_WLBT_LPSEN_LOPC)?;
    clear32(host, SYS_PW_CTRL, r::APDM_HPDN)?;
    clear32(host, SYS_PW_CTRL, APFM_SWLPS)?;
    wait_set(host, SYS_PW_CTRL, r::RDY_SYSPWR)?;

    set32(host, SYS_PW_CTRL, EN_WLON)?;
    set32(host, SYS_PW_CTRL, r::APFN_ONMAC)?;
    wait_clear(host, SYS_PW_CTRL, r::APFN_ONMAC)?;

    for _ in 0..2 {
        set8(host, r::PLATFORM_ENABLE, r::PLATFORM_EN);
        clear8(host, r::PLATFORM_ENABLE, r::PLATFORM_EN);
    }
    set8(host, r::PLATFORM_ENABLE, r::PLATFORM_EN);
    clear32(host, r::SYS_SDIO_CTRL, r::PCIE_CALIB_EN_V1)?;

    let anapar =
        |host: &mut H, value: u8, mask: u8| xtal::write(host, XTAL_SI_ANAPAR_WL, value, mask);
    anapar(host, XTAL_SI_OFF_WEI, XTAL_SI_OFF_WEI)?;
    anapar(host, XTAL_SI_OFF_EI, XTAL_SI_OFF_EI)?;
    anapar(host, 0, XTAL_SI_RFC2RF)?;
    anapar(host, XTAL_SI_PON_WEI, XTAL_SI_PON_WEI)?;
    anapar(host, XTAL_SI_PON_EI, XTAL_SI_PON_EI)?;
    anapar(host, 0, XTAL_SI_SRAM2RFC)?;
    xtal::write(host, r::XTAL_SI_SRAM_CTRL, 0, r::XTAL_SI_SRAM_DIS)?;
    xtal::write(host, r::XTAL_SI_XTAL_XMD_2, 0, r::XTAL_SI_LDO_LPS)?;
    xtal::write(host, r::XTAL_SI_XTAL_XMD_4, 0, r::XTAL_SI_LPS_CAP)?;
    xtal::write(host, r::XTAL_SI_XTAL_DRV, 0, r::XTAL_SI_DRV_LATCH)?;

    set32(host, r::PMC_DBG_CTRL2, r::SYSON_DIS_PMCR_AX_WRMSK)?;
    set32(host, r::SYS_ISO_CTRL, r::ISO_EB2CORE)?;
    clear32(host, r::SYS_ISO_CTRL, r::PWC_EV2EF_B15)?;
    host.pause(1000);
    clear32(host, r::SYS_ISO_CTRL, r::PWC_EV2EF_B14)?;
    clear32(host, r::PMC_DBG_CTRL2, r::SYSON_DIS_PMCR_AX_WRMSK)?;
    set32(
        host,
        r::GPIO0_16_EECS_EESK_LED1_PULL_LOW_EN,
        r::GPIO10_PULL_LOW_EN | r::GPIO16_PULL_LOW_EN_V1,
    )?;
    // Première découpe selon SYS_CFG1 : la vraie version est dans l'efuse
    // (`rtw89_read_efuse_ver`), sauf si l'octet est vierge.
    let mut chip = chip;
    if chip.cv == CHIP_CAV {
        let mut byte = [0u8];
        if efuse::read(host, EF_FV_OFSET, &mut byte).is_ok() {
            let [value] = byte;
            let ecv = value >> 4;
            if ecv != EF_CV_INV {
                chip.cv = ecv;
            }
        }
    }
    clear32(host, WLAN_XTAL_SI_CONFIG, XTAL_SI_ADDR_NOT_CHK)?;
    if chip.cv != CHIP_CAV {
        set32(host, SPSLDO_ON_CTRL1, FPWMDELAY)?;
        set32(host, SPSANA_ON_CTRL1, FPWMDELAY)?;
    }
    set32(host, r::DMAC_FUNC_EN, r::DMAC_FUNCTIONS)?;
    set32(host, r::CMAC_FUNC_EN, r::CMAC_FUNCTIONS)?;
    let pins = read32(host, r::EECS_EESK_FUNC_SEL)?;
    host.write32(
        r::EECS_EESK_FUNC_SEL,
        pins & !r::PINMUX_EESK_FUNC_SEL_MASK | r::PINMUX_EESK_FUNC_SEL_BT_LOG << 4,
    );
    Ok(chip)
}

/// Allume la MAC (`rtw89_mac_pwr_on`) : une MAC trouvée allumée est
/// d'abord éteinte, comme Linux le fait quand l'état n'est pas celui
/// attendu. Rend la puce avec sa version vraie (celle de l'efuse pour
/// une puce que `SYS_CFG1` dit de première découpe).
///
/// # Errors
///
/// [`Error::Timeout`] si une étape ne se fait pas ; [`Error::Absent`] sans
/// carte.
pub fn on<H: Host>(host: &mut H, chip: Chip) -> Result<Chip, Error> {
    if state(host)? == State::On {
        off(host, chip)?;
    }
    let chip = match on_func(host, chip) {
        Ok(chip) => chip,
        // Linux éteint puis rallume une fois.
        Err(Error::Absent) => return Err(Error::Absent),
        Err(_) => {
            off(host, chip)?;
            on_func(host, chip)?
        }
    };
    host.write8(
        SCOREBOARD.saturating_add(3),
        crate::regs::MAC_AX_NOTIFY_TP_MAJOR,
    );
    Ok(chip)
}

/// Ce qu'un pilote fait toujours avant de s'arrêter : si la MAC est
/// allumée, il l'éteint. Rend vrai si elle l'était.
///
/// # Errors
///
/// Comme [`off`].
pub fn shutdown<H: Host>(host: &mut H, chip: Chip) -> Result<bool, Error> {
    match state(host)? {
        State::Off => Ok(false),
        State::On | State::Other(_) => off(host, chip).map(|()| true),
    }
}
