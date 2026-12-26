//! Ce que la sortie montre, et comment on en change : l'image du client,
//! une image du moteur de rendu copiée par la carte, ou l'**image neutre**
//! du pilote.
//!
//! Trois règles :
//!
//! - **rien ne paraît qui n'ait été présenté**. Quand l'offre d'un moteur de
//!   rendu finit (session fermée, moteur mort, blob détruit), l'écran passe
//!   à l'image neutre, noire, que le pilote est seul à tenir. L'image du
//!   client ne revient qu'à sa prochaine présentation : ses pages peuvent
//!   porter un contenu ancien, qu'un écran verrouillé cachait ;
//! - **rien n'est basculé qui ne soit copié**. Une copie part seule, et la
//!   bascule une fois la copie confirmée. Une bascule d'issue incertaine
//!   mène à l'image neutre ; si la carte la refuse aussi, elle est en faute
//!   ([`Broken`]) : le pilote meurt et la relance remet la carte à zéro,
//!   écran éteint ;
//! - **rien n'est retenu qui n'ait été fait**. Une image n'est donnée au
//!   contexte de copie que donnée et typée ; une soumission refusée
//!   condamne le contexte (l'hôte refuse alors toutes les suivantes) : il
//!   est détruit, et refait à la demande. Une destruction refusée interdit
//!   d'en redemander un tant qu'elle n'est pas faite.
//!
//! L'image neutre est faite à la première image d'un moteur de rendu, et
//! aucune n'est montrée sans elle : au moment où il la faut, il ne reste
//! qu'à la montrer.

use quartz_fb::{Damage, RawRect};

use crate::accel;
use crate::blit::{CAPSET_VIRGL2, COPIES_BYTES, TYPED_BYTES, typed};
use crate::command::Command;
use crate::flip::{FLIP_COMMANDS, Flip};
use crate::scanout::Scanout;

/// Images du moteur de rendu données au contexte de copie, au plus.
pub const COPIED: usize = 4;
/// Octets de la commande qui type un blob, en `u32`.
const TYPED_BYTES_U32: u32 = 44;
const _: () = assert!(TYPED_BYTES_U32 as usize == TYPED_BYTES);

/// La carte est en faute : on ne sait plus ce qu'elle montre ou tient.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Broken;

/// La carte, vue d'ici : des lots de commandes, et des pages noires.
pub trait Lots {
    /// Envoie ce lot, sa dernière commande avec une barrière, et attend
    /// toutes les réponses ; `payload` : les octets de sa soumission. Vrai si
    /// la carte a tout fait, faux si elle a refusé une commande (les autres
    /// ont pu être faites).
    ///
    /// # Errors
    ///
    /// [`Broken`] : la carte ment ou ne répond plus.
    fn run(&mut self, commands: &[Command], payload: &[u8]) -> Result<bool, Broken>;

    /// Prépare pour la prochaine commande `Attach` une liste de `pages`
    /// pages noires, que le pilote seul tient ; rend son nombre d'entrées,
    /// ou rien si elle ne tient pas.
    fn blank(&mut self, pages: u64) -> Option<u32>;
}

/// Les numéros que le pilote réserve ici.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Names {
    /// La sortie.
    pub scanout: u32,
    /// Le contexte de copie.
    pub context: u32,
    /// La ressource de l'image neutre.
    pub neutral: u32,
}

/// L'image offerte d'un moteur de rendu, au début d'un blob, à la
/// définition de l'écran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Picture {
    /// La ressource du blob.
    pub resource: u32,
    /// Largeur, en pixels.
    pub width: u32,
    /// Hauteur, en pixels.
    pub height: u32,
    /// Octets d'une ligne à la suivante.
    pub stride: u32,
}

/// Ce que la sortie montre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    /// L'image du client.
    Client,
    /// La copie de l'image de ce blob.
    Blob(u32),
    /// L'image neutre.
    Neutral,
}

/// Le contexte de copie du pilote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Copier {
    /// Pas encore demandé, ou détruit.
    Closed,
    /// L'hôte n'en veut pas, et rien ne reste chez lui : plus demandé avant
    /// un changement de définition.
    Refused,
    /// Sa destruction a été refusée : son numéro ne se reprend pas.
    Lost,
    /// Ouvert, avec les deux ressources de l'image et ces blobs, typés.
    Open([Option<u32>; COPIED]),
}

/// L'image neutre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Neutral {
    Absent,
    /// L'hôte vient de la refuser, et rien n'en reste chez lui : redemandée
    /// à la prochaine image d'un moteur, qui ne se montre pas sans elle.
    Refused,
    /// À moitié faite, et l'hôte refuse de la défaire : son numéro ne se
    /// reprend pas avant. `attached` : il en tient encore les pages.
    Lost {
        attached: bool,
    },
    Ready(Scanout),
}

/// La sortie et ce qu'elle peut montrer.
#[derive(Debug)]
pub struct Stage {
    names: Names,
    /// L'image de balayage, et ses zones à présenter.
    image: Option<(Flip, Damage)>,
    origin: Origin,
    copier: Copier,
    neutral: Neutral,
}

impl Stage {
    /// Une sortie sans image.
    #[must_use]
    pub const fn new(names: Names) -> Self {
        Self {
            names,
            image: None,
            origin: Origin::Client,
            copier: Copier::Closed,
            neutral: Neutral::Absent,
        }
    }

    /// Prend l'image `flip`, déjà mise en place et montrée ; faux si sa
    /// définition ne se présente pas. L'ancienne a été défaite
    /// ([`Stage::close`]).
    pub fn install(&mut self, flip: Flip) -> bool {
        self.image = flip.damage().map(|damage| (flip, damage));
        self.origin = Origin::Client;
        self.image.is_some()
    }

    /// L'image de balayage.
    #[must_use]
    pub fn flip(&self) -> Option<&Flip> {
        self.image.as_ref().map(|(flip, _)| flip)
    }

    /// L'hôte a refusé le contexte de copie ou l'image neutre : l'image d'un
    /// moteur de rendu n'a pas été montrée.
    #[must_use]
    pub const fn refused(&self) -> bool {
        matches!(self.copier, Copier::Refused)
            || matches!(self.neutral, Neutral::Refused | Neutral::Lost { .. })
    }

    /// Toute l'image du client est à présenter.
    pub fn add_all(&mut self) {
        if let Some((_, damage)) = self.image.as_mut() {
            damage.add_all();
        }
    }

    /// Ces zones de l'image du client sont à présenter.
    pub fn add(&mut self, rects: impl Iterator<Item = RawRect>) {
        if let Some((_, damage)) = self.image.as_mut() {
            rects.for_each(|rect| damage.add(rect));
        }
    }

    const fn attach(&self, resource: u32) -> Command {
        Command::Accel(accel::Command::ContextAttach {
            context: self.names.context,
            resource,
        })
    }

    /// Défait ce que l'hôte a de l'image neutre ; faux s'il refuse.
    fn undo_neutral(&mut self, attached: bool, card: &mut impl Lots) -> Result<bool, Broken> {
        let id = self.names.neutral;
        self.neutral = Neutral::Lost { attached };
        if attached {
            if !card.run(&[Command::Detach { id }], &[])? {
                return Ok(false);
            }
            self.neutral = Neutral::Lost { attached: false };
        }
        let done = card.run(&[Command::Unref { id }], &[])?;
        if done {
            self.neutral = Neutral::Refused;
        }
        Ok(done)
    }

    /// Fait au besoin l'image neutre, sans la montrer ; faux si l'hôte la
    /// refuse : ce qui en est créé est défait. Chaque étape a sa réponse : on
    /// sait ce qu'il y a à défaire.
    fn ready_neutral(&mut self, card: &mut impl Lots) -> Result<bool, Broken> {
        match self.neutral {
            Neutral::Ready(_) => return Ok(true),
            Neutral::Lost { attached } => {
                if !self.undo_neutral(attached, card)? {
                    return Ok(false);
                }
            }
            Neutral::Absent | Neutral::Refused => {}
        }
        self.neutral = Neutral::Refused;
        let mode = self.flip().map(|flip| flip.shown().mode());
        let Some(image) = mode.and_then(|mode| Scanout::new(self.names.neutral, mode)) else {
            return Ok(false);
        };
        let Some(entries) = card.blank(image.pages()) else {
            return Ok(false);
        };
        let id = image.id();
        if !card.run(&[image.create()], &[])? {
            return Ok(false);
        }
        let mut attached = false;
        for command in [
            Command::Attach { id, entries },
            Command::Transfer {
                id,
                rect: image.full(),
                offset: 0,
            },
        ] {
            if !card.run(&[command], &[])? {
                self.undo_neutral(attached, card)?;
                return Ok(false);
            }
            attached = true;
        }
        self.neutral = Neutral::Ready(image);
        Ok(true)
    }

    /// Montre l'image neutre ; refusée, la carte est en faute.
    fn hide(&mut self, card: &mut impl Lots) -> Result<(), Broken> {
        let Neutral::Ready(image) = self.neutral else {
            return Err(Broken);
        };
        let shown = card.run(
            &[
                image.show(self.names.scanout),
                Command::Flush {
                    id: image.id(),
                    rect: image.full(),
                },
            ],
            &[],
        )?;
        if !shown {
            return Err(Broken);
        }
        self.origin = Origin::Neutral;
        if let Some((flip, damage)) = self.image.as_mut() {
            flip.offstage();
            damage.add_all();
        }
        Ok(())
    }

    /// Détruit le contexte de copie, avec tout ce qu'il tient.
    fn drop_copier(&mut self, card: &mut impl Lots) -> Result<bool, Broken> {
        let context = self.names.context;
        let destroy = Command::Accel(accel::Command::ContextDestroy { context });
        let done = card.run(&[destroy], &[])?;
        self.copier = if done { Copier::Closed } else { Copier::Lost };
        Ok(done)
    }

    /// Le contexte de copie et ses images, ouvert au besoin ; rien si l'hôte
    /// refuse.
    fn copier(&mut self, card: &mut impl Lots) -> Result<Option<[Option<u32>; COPIED]>, Broken> {
        if self.copier == Copier::Lost && !self.drop_copier(card)? {
            return Ok(None);
        }
        match (self.copier, self.flip().map(Flip::resources)) {
            (Copier::Open(blobs), _) => Ok(Some(blobs)),
            (Copier::Closed, Some([a, b])) => {
                let create = Command::Accel(accel::Command::ContextCreate {
                    context: self.names.context,
                    capset: CAPSET_VIRGL2,
                });
                if !card.run(&[create], &[])? {
                    self.copier = Copier::Refused;
                    return Ok(None);
                }
                if !card.run(&[self.attach(a), self.attach(b)], &[])? {
                    if self.drop_copier(card)? {
                        self.copier = Copier::Refused;
                    }
                    return Ok(None);
                }
                let blobs = [None; COPIED];
                self.copier = Copier::Open(blobs);
                Ok(Some(blobs))
            }
            _ => Ok(None),
        }
    }

    /// Donne cette image au contexte de copie, et la type ; faux si l'hôte
    /// refuse, ou s'il n'y a plus de place.
    fn admit(&mut self, picture: Picture, card: &mut impl Lots) -> Result<bool, Broken> {
        let Some(mut blobs) = self.copier(card)? else {
            return Ok(false);
        };
        let resource = picture.resource;
        if blobs.contains(&Some(resource)) {
            return Ok(true);
        }
        let Some(free) = blobs.iter_mut().find(|slot| slot.is_none()) else {
            return Ok(false);
        };
        if !card.run(&[self.attach(resource)], &[])? {
            return Ok(false);
        }
        let submit = Command::Accel(accel::Command::Submit {
            context: self.names.context,
            bytes: TYPED_BYTES_U32,
        });
        let size = (picture.width, picture.height);
        if !card.run(&[submit], &typed(resource, size, picture.stride))? {
            self.drop_copier(card)?;
            return Ok(false);
        }
        *free = Some(resource);
        self.copier = Copier::Open(blobs);
        Ok(true)
    }

    /// Reprend les images dont l'offre a fini. Si l'écran portait l'une
    /// d'elles, il passe à l'image neutre (rend vrai), et y reste jusqu'à une
    /// présentation.
    ///
    /// # Errors
    ///
    /// [`Broken`] : la carte est en faute, ou ne veut pas cacher l'image.
    pub fn retire(
        &mut self,
        offered: impl Fn(u32) -> bool,
        card: &mut impl Lots,
    ) -> Result<bool, Broken> {
        let ended = matches!(self.origin, Origin::Blob(shown) if !offered(shown));
        if ended {
            self.hide(card)?;
        }
        if let Copier::Open(mut blobs) = self.copier {
            for slot in &mut blobs {
                if let Some(resource) = *slot
                    && !offered(resource)
                {
                    *slot = None;
                    // Refusé, l'hôte le reprend avec la ressource elle-même,
                    // dont le numéro ne ressert jamais.
                    let context = self.names.context;
                    let detach = accel::Command::ContextDetach { context, resource };
                    card.run(&[Command::Accel(detach)], &[])?;
                }
            }
            self.copier = Copier::Open(blobs);
        }
        Ok(ended)
    }

    /// Éteint la sortie et défait tout ce qu'elle montrait, avant que
    /// l'image de balayage change.
    ///
    /// # Errors
    ///
    /// [`Broken`] : une image n'est pas défaite ; ses pages ne sont pas à
    /// rendre.
    pub fn close(&mut self, card: &mut impl Lots) -> Result<(), Broken> {
        if matches!(self.copier, Copier::Open(_)) {
            self.drop_copier(card)?;
        }
        if let Some((flip, _)) = self.image.take()
            && !card.run(&flip.teardown(self.names.scanout), &[])?
        {
            return Err(Broken);
        }
        let left = match self.neutral {
            Neutral::Ready(_) => Some(true),
            Neutral::Lost { attached } => Some(attached),
            Neutral::Absent | Neutral::Refused => None,
        };
        if let Some(attached) = left {
            self.undo_neutral(attached, card)?;
        }
        match self.neutral {
            // Ses pages sont encore chez l'hôte.
            Neutral::Lost { attached: true } => return Err(Broken),
            // Seul son numéro y reste : défait avant la prochaine.
            Neutral::Lost { attached: false } => {}
            _ => self.neutral = Neutral::Absent,
        }
        if self.copier == Copier::Refused {
            self.copier = Copier::Closed;
        }
        self.origin = Origin::Client;
        Ok(())
    }

    /// Montre cette image offerte, changée dans `rects` depuis l'image
    /// montrée (aucun : partout ; tous hors de l'écran, pour une autre image
    /// que la montrée : partout aussi). La carte en copie les zones dans
    /// l'image cachée, puis bascule ; le blob lui-même n'est pas balayé : ce
    /// que le moteur y écrit **après la réponse** ne se voit pas. Rend les
    /// zones et leurs pixels ; rien si la carte refuse : l'écran garde alors
    /// son image, ou passe à la neutre.
    ///
    /// # Errors
    ///
    /// [`Broken`].
    pub fn show(
        &mut self,
        picture: Picture,
        rects: impl Iterator<Item = RawRect>,
        card: &mut impl Lots,
    ) -> Result<Option<(u64, u64)>, Broken> {
        if !self.ready_neutral(card)? || !self.admit(picture, card)? {
            return Ok(None);
        }
        // Une bascule du client d'issue incertaine : rien n'est copié tant
        // que l'une des deux est peut-être à l'écran.
        if self.flip().is_some_and(Flip::unsure) {
            self.hide(card)?;
        }
        let Some((flip, _)) = self.image.as_mut() else {
            return Ok(None);
        };
        let Some(mut zones) = flip.damage() else {
            return Ok(None);
        };
        let same = self.origin == Origin::Blob(picture.resource);
        let mut told = false;
        for rect in rects {
            told = true;
            zones.add(rect);
        }
        if !told || zones.is_empty() && !same {
            zones.add_all();
        }
        let presented = (zones.rects().len() as u64, zones.pixels());
        if zones.is_empty() {
            return Ok(Some(presented));
        }
        if !matches!(self.origin, Origin::Blob(_)) {
            flip.refresh();
        }
        let mut payload = [0; COPIES_BYTES];
        let names = (picture.resource, self.names.context);
        let (copy, len) = flip.copy_blob(&zones, names, &mut payload);
        if !card.run(&[copy], payload.get(..len).unwrap_or(&[]))? {
            flip.refresh();
            self.drop_copier(card)?;
            return Ok(None);
        }
        if !card.run(&flip.reveal(&zones, self.names.scanout), &[])? {
            self.hide(card)?;
            return Ok(None);
        }
        self.origin = Origin::Blob(picture.resource);
        Ok(Some(presented))
    }

    /// Présente l'image du client : ses zones abîmées, ou toute l'image si
    /// l'écran en montrait une autre. Rend les zones et leurs pixels ; rien si
    /// la carte refuse.
    ///
    /// # Errors
    ///
    /// [`Broken`].
    pub fn present(&mut self, card: &mut impl Lots) -> Result<Option<(u64, u64)>, Broken> {
        let Some((flip, damage)) = self.image.as_mut() else {
            return Ok(None);
        };
        let away = self.origin != Origin::Client;
        if away {
            damage.add_all();
            flip.refresh();
        }
        let zones = *damage;
        if zones.is_empty() {
            return Ok(Some((0, 0)));
        }
        // En deux lots tant que la cachée peut porter une image du moteur de
        // rendu ; en un seul ensuite.
        let apart = flip.stale();
        let mut commands = [Command::GetDisplayInfo; FLIP_COMMANDS];
        let count = if apart {
            flip.copy_pages(&zones, self.names.scanout, &mut commands)
        } else {
            flip.present(&zones, self.names.scanout, &mut commands)
        };
        if !card.run(commands.get(..count).unwrap_or(&[]), &[])? {
            // Une copie seule n'a rien changé à l'écran.
            if apart {
                flip.refresh();
            } else {
                flip.forget();
            }
            return Ok(None);
        }
        if apart && !card.run(&flip.reveal(&zones, self.names.scanout), &[])? {
            if away {
                self.hide(card)?;
            } else {
                flip.forget();
            }
            return Ok(None);
        }
        damage.clear();
        self.origin = Origin::Client;
        Ok(Some((zones.rects().len() as u64, zones.pixels())))
    }
}
