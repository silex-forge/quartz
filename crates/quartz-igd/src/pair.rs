//! Deux images tenues à jour par les seules zones changées.

use quartz_fb::{Damage, Geometry, RawRect};

/// Ce qui manque à chacune de nos deux images pour être celle du client.
#[derive(Debug, Clone, Copy)]
pub struct Pair {
    behind: [Damage; 2],
}

impl Pair {
    /// Deux images dont on ne sait rien : tout leur manque.
    #[must_use]
    pub fn new(geometry: &Geometry) -> Self {
        let mut pair = Self {
            behind: [Damage::new(geometry), Damage::new(geometry)],
        };
        pair.add_all();
        pair
    }

    /// Le client a changé cette zone.
    pub fn add(&mut self, rect: RawRect) {
        for behind in &mut self.behind {
            behind.add(rect);
        }
    }

    /// Le client a pu tout changer.
    pub fn add_all(&mut self) {
        for behind in &mut self.behind {
            behind.add_all();
        }
    }

    /// Ce qu'il faut copier dans l'image de rang `rank` avant de la
    /// montrer.
    #[must_use]
    pub fn missing(&self, rank: usize) -> Damage {
        let [one, two] = &self.behind;
        if rank == 0 { *one } else { *two }
    }

    /// L'image de rang `rank` a tout reçu et elle est à l'écran.
    pub fn shown(&mut self, rank: usize) {
        if let Some(behind) = self.behind.get_mut(rank) {
            behind.clear();
        }
    }
}
