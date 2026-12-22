//! Taille d'une entrée de l'image de démarrage que `boot-entry:` donne :
//! le calcul des pages à projeter, sans dépendance, pour s'essayer sur
//! l'hôte (`quartz-rt` ne se teste pas : il porte le gestionnaire de
//! panique de Basalte ; `quartz-image` inclut ce fichier pour ses essais).

/// Taille d'une page.
const PAGE: u64 = 4096;

/// Pages à projeter pour une entrée de `bytes` octets dans une mémoire de
/// `memory` octets ; `None` pour une entrée vide ou plus longue que sa
/// mémoire (un bloc de départ qui mentirait).
#[must_use]
pub const fn pages(bytes: u64, memory: u64) -> Option<u64> {
    if bytes == 0 || bytes > memory {
        return None;
    }
    Some(bytes.div_ceil(PAGE))
}

#[cfg(test)]
mod tests {
    use super::pages;

    #[test]
    fn an_entry_takes_only_its_own_pages() {
        assert_eq!(pages(1, 4096), Some(1));
        assert_eq!(pages(4096, 4096), Some(1));
        assert_eq!(pages(4097, 8192), Some(2));
        // Une image bien plus grande que l'entrée : seules ses pages.
        assert_eq!(pages(5000, 1 << 30), Some(2));
    }

    #[test]
    fn an_empty_or_lying_entry_is_refused() {
        assert_eq!(pages(0, 4096), None);
        assert_eq!(pages(4097, 4096), None);
        assert_eq!(pages(u64::MAX, u64::MAX - 1), None);
        assert_eq!(pages(u64::from(u32::MAX), 0), None);
    }
}
