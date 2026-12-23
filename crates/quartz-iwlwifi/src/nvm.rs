// SPDX-License-Identifier: BSD-3-Clause
// Copyright (C) 2005-2014, 2018-2026 Intel Corporation
// Copyright (C) 2013-2015 Intel Mobile Communications GmbH
// Copyright (C) 2016-2017 Intel Deutschland GmbH
// Portage de `iwl_set_hw_address_from_csr` et `iwl_flip_hw_address`
// (iwl-nvm-parse.c, Linux v7.4), sous BSD-3-Clause.
//! Ce que la carte dit d'elle-même après son initialisation (jalon J3) :
//! pour l'instant, son adresse MAC.

use crate::csr::{CSR_MAC_ADDR0_OTP, CSR_MAC_ADDR0_STRAP, CSR_MAC_ADDR1_OTP, CSR_MAC_ADDR1_STRAP};
use crate::{Error, Host};

/// Une adresse MAC, opaque : ni `Debug` ni `Display`, pour qu'aucun
/// formatage ne l'écrive entière par mégarde. Seuls ses trois premiers
/// octets (le fabricant) se lisent pour le journal
/// ([`MacAddress::manufacturer`]) ; les six ne se lisent que par
/// [`MacAddress::octets_for_mac_config`], réservé à la configuration de
/// la MAC de la carte.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct MacAddress([u8; 6]);

impl MacAddress {
    /// Les trois premiers octets (OUI), les seuls que le journal voit.
    #[must_use]
    pub const fn manufacturer(&self) -> [u8; 3] {
        let [a, b, c, ..] = self.0;
        [a, b, c]
    }

    /// Les six octets, pour configurer la MAC de la carte et rien d'autre :
    /// ne les écrivez jamais au journal.
    #[must_use]
    pub const fn octets_for_mac_config(&self) -> [u8; 6] {
        self.0
    }
}

/// L'adresse MAC de la carte : celle que le fabricant a fusée, sinon celle
/// de l'OTP, comme Linux (`iwl_get_nvm`).
///
/// # Errors
///
/// [`Error::Absent`] si les quatre registres lisent tout à un ;
/// [`Error::Firmware`] si aucune des deux n'est une adresse individuelle
/// non nulle (`is_valid_ether_addr`).
pub fn mac_address(host: &mut impl Host) -> Result<MacAddress, Error> {
    let words = [
        CSR_MAC_ADDR0_STRAP,
        CSR_MAC_ADDR1_STRAP,
        CSR_MAC_ADDR0_OTP,
        CSR_MAC_ADDR1_OTP,
    ]
    .map(|offset| host.read32(offset));
    if words.iter().all(|word| *word == u32::MAX) {
        return Err(Error::Absent);
    }
    let [strap0, strap1, otp0, otp1] = words;
    [flip(strap0, strap1), flip(otp0, otp1)]
        .into_iter()
        .find(valid)
        .map(MacAddress)
        .ok_or(Error::Firmware)
}

/// Les trois derniers octets de chacune des deux adresses de la carte
/// (fusibles, puis OTP) qui en est une, pour le seul filtre du diagnostic
/// d'un arrêt ([`crate::init`]) : jamais rendus hors de la crate.
pub(crate) fn address_tails(host: &mut impl Host) -> [Option<[u8; 3]>; 2] {
    let [strap0, strap1, otp0, otp1] = [
        CSR_MAC_ADDR0_STRAP,
        CSR_MAC_ADDR1_STRAP,
        CSR_MAC_ADDR0_OTP,
        CSR_MAC_ADDR1_OTP,
    ]
    .map(|offset| host.read32(offset));
    [flip(strap0, strap1), flip(otp0, otp1)].map(|address| {
        let [.., d, e, f] = address;
        valid(&address).then_some([d, e, f])
    })
}

/// `iwl_flip_hw_address` : octets 3, 2, 1, 0 du premier mot, puis 1, 0 du
/// second.
fn flip(first: u32, second: u32) -> [u8; 6] {
    let [a0, a1, a2, a3] = first.to_le_bytes();
    let [b0, b1, _, _] = second.to_le_bytes();
    [a3, a2, a1, a0, b1, b0]
}

/// `is_valid_ether_addr` : ni une adresse de groupe, ni zéro.
fn valid(address: &[u8; 6]) -> bool {
    address.first().is_some_and(|first| first & 1 == 0) && address.iter().any(|byte| *byte != 0)
}
