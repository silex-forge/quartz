//! Le journal d'un service : des morceaux de texte assemblés en lignes
//! que le noyau signe du nom du service.

use quartz_wire::journal::{Journal, LINE_MAX};

/// Les lignes rendues par `journal` pour ces morceaux.
fn lines(journal: &mut Journal, pieces: &[&[u8]]) -> Vec<Vec<u8>> {
    let mut written = Vec::new();
    for piece in pieces {
        journal.feed(piece, &mut |line| written.push(line.to_vec()));
    }
    written
}

#[test]
fn a_line_is_written_at_its_end_without_the_name_of_the_service() {
    let mut journal = Journal::new();
    assert_eq!(
        lines(&mut journal, &[b"ps2: keyboard ready (set 2)\n"]),
        [b"keyboard ready (set 2)".to_vec()]
    );
}

#[test]
fn pieces_are_gathered_until_the_end_of_the_line() {
    let mut journal = Journal::new();
    assert_eq!(
        lines(&mut journal, &[b"ps2: FAILED ", b"self-test"]),
        [] as [Vec<u8>; 0]
    );
    assert_eq!(
        lines(&mut journal, &[b"\n"]),
        [b"FAILED self-test".to_vec()]
    );
}

#[test]
fn several_lines_in_one_piece_are_written_one_by_one() {
    let mut journal = Journal::new();
    assert_eq!(
        lines(
            &mut journal,
            &[b"xhci: port 7: mouse\nxhci: interrupts delivered\nxhci: p"]
        ),
        [b"port 7: mouse".to_vec(), b"interrupts delivered".to_vec()]
    );
    assert_eq!(
        lines(&mut journal, &[b"ort 2: keyboard\n"]),
        [b"port 2: keyboard".to_vec()]
    );
}

#[test]
fn only_a_short_name_at_the_start_is_removed() {
    let mut journal = Journal::new();
    // Pas de nom : rien n'est retiré.
    assert_eq!(
        lines(&mut journal, &[b"no name here\n"]),
        [b"no name here".to_vec()]
    );
    // Un mot suivi de « : » plus loin dans la ligne n'est pas un nom.
    assert_eq!(
        lines(&mut journal, &[b"Bad name: kept\n", b"two words: kept\n"]),
        [b"Bad name: kept".to_vec(), b"two words: kept".to_vec()]
    );
    // Un nom : minuscules, chiffres et tirets, seize octets au plus.
    assert_eq!(lines(&mut journal, &[b"ps2-0: ok\n"]), [b"ok".to_vec()]);
    assert_eq!(
        lines(&mut journal, &[b"abcdefghijklmnopq: seventeen\n"]),
        [b"abcdefghijklmnopq: seventeen".to_vec()]
    );
    assert_eq!(
        lines(&mut journal, &[b"abcdefghijklmnop: sixteen\n"]),
        [b"sixteen".to_vec()]
    );
    // Un nom vide n'en est pas un.
    assert_eq!(lines(&mut journal, &[b": kept\n"]), [b": kept".to_vec()]);
    // Deux-points sans espace : pas un nom.
    assert_eq!(lines(&mut journal, &[b"00:1f.0\n"]), [b"00:1f.0".to_vec()]);
}

#[test]
fn an_empty_line_is_not_written() {
    let mut journal = Journal::new();
    assert_eq!(
        lines(&mut journal, &[b"\n", b"ps2: \n", b"\n\n"]),
        [] as [Vec<u8>; 0]
    );
}

#[test]
fn a_long_line_is_cut_into_full_lines_and_only_its_start_loses_a_name() {
    let mut journal = Journal::new();
    let mut text = b"fb: ".to_vec();
    text.extend(core::iter::repeat_n(b'a', LINE_MAX));
    text.extend_from_slice(b"b: c\n");
    let written = lines(&mut journal, &[&text]);
    // Le tampon tient LINE_MAX octets, nom compris : la première ligne en
    // perd quatre, la suite garde son « b: ».
    assert_eq!(written.len(), 2);
    assert_eq!(written[0], vec![b'a'; LINE_MAX - 4]);
    assert_eq!(written[1], b"aaaab: c".to_vec());
    // La ligne suivante est de nouveau un début de ligne.
    assert_eq!(lines(&mut journal, &[b"fb: next\n"]), [b"next".to_vec()]);
}

#[test]
fn no_written_line_is_longer_than_the_kernel_takes() {
    // Campagne : morceaux quelconques ; toute ligne rendue tient dans
    // LINE_MAX, n'a pas de saut, et rien n'est perdu hors des noms.
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for _ in 0..500 {
        let mut journal = Journal::new();
        let mut fed = 0usize;
        let mut ends = 0usize;
        let mut kept = 0usize;
        let mut count = 0usize;
        for _ in 0..(next() % 12) {
            let piece: Vec<u8> = (0..next() % 200)
                .map(|_| match next() % 9 {
                    0 => b'\n',
                    1 => b':',
                    2 => b' ',
                    other => b'a' + u8::try_from(other).unwrap_or(0),
                })
                .collect();
            fed += piece.iter().filter(|&&byte| byte != b'\n').count();
            ends += piece.iter().filter(|&&byte| byte == b'\n').count();
            journal.feed(&piece, &mut |line| {
                assert!(!line.is_empty() && line.len() <= LINE_MAX);
                assert!(!line.contains(&b'\n'));
                kept += line.len();
                count += 1;
            });
        }
        // Rien n'est inventé ; au plus un nom de 16 octets et « : » retirés
        // par ligne, écrite ou vide, et le reste attend dans le tampon.
        assert!(kept <= fed);
        assert!(fed - kept <= journal.pending().len() + 18 * (count + ends));
    }
}

#[test]
fn a_journal_resumes_a_line_kept_elsewhere() {
    // Le service range l'état entre deux appels : la ligne commencée et
    // le fait qu'elle continue une ligne coupée.
    let mut journal = Journal::new();
    assert!(lines(&mut journal, &[b"ps2: no mou"]).is_empty());
    assert_eq!(journal.pending(), b"ps2: no mou");
    assert!(!journal.continued());
    let mut resumed = Journal::resume(journal.pending(), journal.continued());
    assert_eq!(lines(&mut resumed, &[b"se\n"]), [b"no mouse".to_vec()]);

    let mut cut = Journal::resume(b"fb: tail", true);
    assert!(cut.continued());
    assert_eq!(lines(&mut cut, &[b"\n"]), [b"fb: tail".to_vec()]);
    assert!(!cut.continued());

    // Un état trop long pour le tampon n'est pas repris.
    let long = [b'a'; LINE_MAX + 1];
    assert_eq!(Journal::resume(&long, false).pending(), b"");
}
