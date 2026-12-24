// SPDX-License-Identifier: BSD-3-Clause
//! Une sortie `Debug` ne montre pas les octets d'un micrologiciel, ni la
//! charge d'une réponse : leur nombre seulement (relecture de c9dccd8, m5).

use quartz_essai::leaks;
use quartz_iwlwifi::boot::PnvmPlan;
use quartz_iwlwifi::pnvm::Chunk;
use quartz_iwlwifi::ucode::Section;

#[test]
fn debug_of_firmware_bytes_gives_only_their_length() {
    let data = &[0x5A, 0xC3, 0x96, 0x7E, 0x11][..];
    for text in [
        format!("{:?}", PnvmPlan::Kept(data, 3)),
        format!("{:?}", Chunk { offset: 1, data }),
        format!("{:?}", Section { offset: 1, data }),
    ] {
        assert!(text.contains("<5 bytes>"), "{text}");
        assert!(!leaks(text.as_bytes(), data), "{text}");
    }
    assert_eq!(format!("{:?}", PnvmPlan::SetAside(3)), "SetAside(3)");
    assert_eq!(format!("{:?}", PnvmPlan::Absent), "Absent");
}
