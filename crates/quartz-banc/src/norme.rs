//! Constantes et dispositions de structures de virtio, tirées des en-têtes
//! publiés de Linux (`scripts/table-virtio.py`, fichier
//! `donnees/linux-virtio.tsv`) : la source indépendante contre laquelle
//! les tests comparent ce que les crates écrivent et lisent.

const TABLE: &str = include_str!("../donnees/linux-virtio.tsv");

/// Colonnes de la ligne de sorte `kind` et de nom `name`.
fn line(kind: &str, name: &str) -> Vec<&'static str> {
    // Les deux premières colonnes d'abord, sans rien allouer : sous Miri,
    // découper chaque ligne de la table coûtait plus de 150 s à un essai.
    TABLE
        .lines()
        .filter(|line| {
            let mut columns = line.split('\t');
            columns.next() == Some(kind) && columns.next() == Some(name)
        })
        .map(|line| line.split('\t').collect::<Vec<_>>())
        .find(|columns| columns.len() >= 3)
        .unwrap_or_else(|| panic!("{name} absent des en-têtes"))
}

/// Valeur d'une constante (`#define` ou énumération).
pub fn constant(name: &str) -> u64 {
    line("C", name)[2].parse().unwrap()
}

/// Décalage et taille du champ `structure.champ`.
pub fn field(name: &str) -> (usize, usize) {
    let columns = line("F", name);
    (columns[2].parse().unwrap(), columns[3].parse().unwrap())
}

/// Taille d'une structure.
pub fn size(name: &str) -> usize {
    line("S", name)[2].parse().unwrap()
}
