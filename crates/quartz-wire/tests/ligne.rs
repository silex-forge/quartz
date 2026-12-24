//! La ligne du journal : ce qu'elle montre d'une adresse et du matériel,
//! et son saut de ligne.

use quartz_essai::leaks;
use quartz_wire::discreet::{Bytes, Masked};
use quartz_wire::journal::LINE_MAX;
use quartz_wire::line::{HardwareText, Line};

const ADDRESS: [u8; 6] = [0x02, 0xA1, 0xB2, 0xC3, 0xD4, 0xE5];

#[test]
fn an_address_is_written_by_half() {
    let line = Line::new().text(b"at ").address(Masked::of(ADDRESS));
    assert_eq!(line.bytes(), b"at 02:a1:b2:xx:xx:xx");
    let masked = Masked::of(ADDRESS);
    assert_eq!(format!("{masked:?}"), "02:a1:b2:xx:xx:xx");
    // La moitié est perdue, pas cachée : deux cartes du même fabricant
    // donnent la même valeur.
    assert_eq!(masked, Masked::of([0x02, 0xA1, 0xB2, 0, 0, 0]));
}

#[test]
fn hardware_text_is_printable_and_trimmed() {
    let mut model = [b' '; 40];
    model[..9].copy_from_slice(b"DISK\x1b[2J ");
    let line = Line::new().hardware(HardwareText::model(&model)).text(b".");
    assert_eq!(line.bytes(), b"DISK?[2J.");
    let line = Line::new()
        .hardware(HardwareText::signature(*b"XSDT"))
        .hardware(HardwareText::maker(*b"RH\n"));
    assert_eq!(line.bytes(), b"XSDTRH?");
    assert_eq!(
        format!("{:?}", HardwareText::model(&model)),
        "HardwareText(<8 bytes>)"
    );
}

#[test]
fn numbers_are_written_whole() {
    let line = Line::new()
        .hex(0x0F)
        .text(b" ")
        .decimal(u64::MAX)
        .text(b" ")
        .signed(-7)
        .signed(7);
    assert_eq!(line.bytes(), b"0f 18446744073709551615 -7+7");
    assert_eq!(Line::default().decimal(0).bytes(), b"0");
}

#[test]
fn a_full_line_keeps_its_end_and_drops_what_overflows() {
    let full = (0..LINE_MAX).fold(Line::new(), |line, _| line.text(b"x"));
    let over = full.text(b"y");
    assert_eq!(over.bytes().len(), LINE_MAX);
    let ended = over.ended();
    assert_eq!(ended.bytes().len(), LINE_MAX);
    assert!(ended.bytes().ends_with(b"x\n"));
    assert_eq!(Line::new().text(b"a").ended().bytes(), b"a\n");
}

#[test]
fn debug_of_a_line_gives_only_its_length() {
    let line = Line::new().text(b"secret");
    let text = format!("{line:?} {:?}", Bytes(3));
    assert_eq!(text, "Line(<6 bytes>) <3 bytes>");
    assert!(!leaks(text.as_bytes(), b"secret"));
}
