//! Côté pilote : dessiner dans l'image que l'écran ne lit pas, demander
//! qu'elle soit montrée, et ne redessiner dans l'autre qu'une fois la
//! bascule vue.

use quartz_fb::{Damage, Geometry, RawFormat, RawMode, RawRect};
use quartz_wire::Call;
use quartz_wire::gpu::{Action, Server};

use super::eye::{CONFIRM_FRAMES, Eye, Pulse};
use super::hour::Hour;
use super::{Doubt, Want, decision};
use crate::screen::look;
use crate::{Abstain, Clock, Firmware, Outcome, PAGE, Plan, Registers, Stolen, examine, stolen};

/// Au plus entre deux signes de vie du pilote : 500 ms, le quart de
/// [`super::TENURE_NS`].
pub const RENEW_NS: u64 = 500_000_000;

/// La mémoire où le compositeur compose, à lignes serrées, et celle de nos
/// deux images.
pub trait Canvas {
    /// Copie `bytes` octets, de `from` dans la première à `to` dans la
    /// seconde. Faux : une plage sort de sa mémoire.
    fn copy(&mut self, to: u64, from: u64, bytes: usize) -> bool;
    /// Met à zéro les deux images entières.
    fn wipe(&mut self);
    /// Ce qui est copié avant est visible de la carte avant ce qui suit.
    fn flush(&mut self);
}

/// Le gestionnaire, qui tient le prêt ([`super::Loan`]).
pub trait Lender {
    /// Lui demande `want` au titre de `decision`. Faux : refusé, ou sans
    /// réponse.
    fn ask(&mut self, decision: u64, want: Want) -> bool;
}

/// Ce que l'écran montre, pour le pilote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    /// L'image du micrologiciel.
    Firmware,
    /// La nôtre, de ce rang.
    Ours(usize),
    /// Un doute : à quitter ([`Swap::leave`]).
    Doubted,
    /// Quitté ; le gestionnaire n'a pas confirmé le retour.
    Lost,
    /// Quitté, retour confirmé : acquis pour toujours.
    Returned,
}

/// L'enchaînement des images.
#[derive(Debug, Clone, Copy)]
pub struct Swap {
    eye: Eye,
    plan: Plan,
    /// La mémoire volée où sont les images prêtées.
    stolen: Stolen,
    /// Ce que le gestionnaire doit avoir compris aussi.
    decision: u64,
    /// Ce qui manque à chaque image pour être celle du compositeur.
    behind: [Damage; 2],
    screen: Screen,
    /// Le balayage, suivi depuis le premier regard.
    pulse: Option<Pulse>,
    /// L'heure du signe de vie suivant.
    due: u64,
}

impl Swap {
    /// Part de l'écran que le passage à blanc `survey` a jugé, s'il est
    /// encore celui-là. **Un verdict négatif est le verdict.**
    ///
    /// # Errors
    ///
    /// La raison de laisser l'écran au micrologiciel.
    pub fn new(card: &mut impl Registers, survey: &Outcome) -> Result<Self, Abstain> {
        let (plan, stolen) = (survey.verdict?, survey.stolen?);
        let firmware = examine(card)?;
        if survey.firmware != Ok(firmware) {
            return Err(Abstain::Changed);
        }
        let stride = firmware.width.saturating_mul(4);
        let geometry = Geometry::new(&RawMode {
            width: firmware.width,
            height: firmware.height,
            stride,
            bytes: canvas(&firmware),
            format: RawFormat::Bgrx,
        })
        .map_err(|_| Abstain::Place)?;
        let mut all = Damage::new(&geometry);
        all.add_all();
        Ok(Self {
            eye: Eye {
                firmware,
                trouble: look(card, &firmware).trouble,
            },
            plan,
            stolen,
            decision: decision(&firmware, &stolen, &plan),
            behind: [all; 2],
            screen: Screen::Firmware,
            pulse: None,
            due: 0,
        })
    }

    /// L'empreinte à présenter pour recevoir les images.
    #[must_use]
    pub const fn decision(&self) -> u64 {
        self.decision
    }

    /// L'écran repris.
    #[must_use]
    pub const fn firmware(&self) -> &Firmware {
        &self.eye.firmware
    }

    /// Des fautes que la carte disait déjà avant nous sont ignorées.
    #[must_use]
    pub const fn troubled(&self) -> bool {
        self.eye.trouble != 0
    }

    /// Octets de la mémoire où le compositeur compose, en pages entières.
    #[must_use]
    pub const fn canvas(&self) -> u64 {
        canvas(&self.eye.firmware)
    }

    /// Octets des deux images.
    #[must_use]
    pub const fn images(&self) -> u64 {
        self.plan.lent()
    }

    /// Le compositeur a changé cette zone.
    pub fn add(&mut self, rect: RawRect) {
        for behind in &mut self.behind {
            behind.add(rect);
        }
    }

    /// Le compositeur a pu tout changer.
    pub fn add_all(&mut self) {
        for behind in &mut self.behind {
            behind.add_all();
        }
    }

    /// Montre ce que le compositeur a composé, et revient quand la carte le
    /// lit : l'image d'avant est alors libre. Rend les rectangles et les
    /// pixels copiés.
    ///
    /// # Errors
    ///
    /// [`Doubt`] : l'écran est perdu, et n'est **pas encore quitté**. Le dire à
    /// qui attend, puis appeler [`Self::leave`], qui interroge le gestionnaire
    /// et peut attendre.
    pub fn present(
        &mut self,
        board: &mut (impl Registers + Lender + Canvas + Clock),
    ) -> Result<(u64, u64), Doubt> {
        // L'heure se relit en dernier : manquée plus tôt, elle y manque encore.
        let done = self.flip(&mut Hour::new(board));
        self.judge(done)
    }

    /// Au premier doute, l'écran est à quitter ; déjà quitté, il le reste.
    fn judge<T>(&mut self, done: Result<T, Doubt>) -> Result<T, Doubt> {
        if done.is_err() && self.tenant().is_ok() {
            self.screen = Screen::Doubted;
        }
        done
    }

    fn flip(
        &mut self,
        board: &mut (impl Registers + Lender + Canvas + Clock),
    ) -> Result<(u64, u64), Doubt> {
        let rank = match self.screen {
            Screen::Firmware => 0,
            Screen::Ours(on) => usize::from(on == 0),
            _ => return Err(Doubt::Refused),
        };
        let (Some(&image), Some(&damage)) = (self.plan.images.get(rank), self.behind.get(rank))
        else {
            return Err(Doubt::Refused);
        };
        self.at_rest(board)?;
        if !self.draw(board, rank, &damage) {
            return Err(Doubt::Memory);
        }
        board.flush();
        self.at_rest(board)?;
        if !board.ask(
            self.decision,
            Want::Show(u8::try_from(rank).unwrap_or(u8::MAX)),
        ) {
            return Err(Doubt::Refused);
        }
        // La première : des balayages entiers avant d'y croire. Ensuite,
        // l'adresse prise suffit, et le compteur se juge au regard suivant.
        // Le gestionnaire l'a vue prise ; ceci ne croit que la carte.
        let first = self.screen == Screen::Firmware;
        let frames = if first { CONFIRM_FRAMES } else { 0 };
        self.eye.confirm(board, image, true, frames)?;
        self.screen = Screen::Ours(rank);
        if let Some(behind) = self.behind.get_mut(rank) {
            behind.clear();
        }
        self.schedule(board)?;
        Ok((damage.rects().len() as u64, damage.pixels()))
    }

    /// L'écran montre bien ce que l'on y a laissé, et rien n'est en chemin.
    /// Le balayage n'a pas cessé depuis le regard d'avant.
    fn at_rest(&mut self, board: &mut (impl Registers + Clock)) -> Result<(), Doubt> {
        let seen = self.eye.glance(board, &mut self.pulse)?;
        if !self.stays(board) {
            return Err(Doubt::Changed);
        }
        let expected = match self.screen {
            Screen::Ours(rank) => self.plan.images.get(rank).copied(),
            _ => Some(self.eye.firmware.surface),
        };
        ((Some(seen.armed), Some(seen.live)) == (expected, expected))
            .then_some(())
            .ok_or(Doubt::Changed)
    }

    /// Les images prêtées sont-elles encore dans la mémoire volée de la carte ?
    /// Sinon, ces pages sont peut-être à un autre : ne plus y écrire.
    fn stays(&self, card: &mut impl Registers) -> bool {
        stolen(card) == Ok(self.stolen)
    }

    /// Copie `damage` dans l'image de rang `rank`, que l'écran ne lit pas.
    fn draw(&self, board: &mut impl Canvas, rank: usize, damage: &Damage) -> bool {
        let firmware = self.eye.firmware;
        let start = (self.plan.lent() / 2).saturating_mul(rank as u64);
        let (from, to) = (
            u64::from(firmware.width).saturating_mul(4),
            u64::from(firmware.stride),
        );
        damage.rects().iter().all(|rect| {
            let left = u64::from(rect.x0()).saturating_mul(4);
            let bytes = rect.x1().saturating_sub(rect.x0()).saturating_mul(4) as usize;
            (rect.y0()..rect.y1()).all(|line| {
                let at = |pitch: u64| u64::from(line).saturating_mul(pitch).saturating_add(left);
                board.copy(start.saturating_add(at(to)), at(from), bytes)
            })
        })
    }

    /// Dit au gestionnaire que ce pilote vit et que son image, s'il en a
    /// montré une, est bien à l'écran.
    ///
    /// # Errors
    ///
    /// [`Doubt`], comme [`Self::present`].
    pub fn renew(&mut self, board: &mut (impl Registers + Lender + Clock)) -> Result<(), Doubt> {
        let done = self.sign(board);
        self.judge(done)
    }

    fn sign(&mut self, board: &mut (impl Registers + Lender + Clock)) -> Result<(), Doubt> {
        self.tenant()?;
        self.at_rest(board)?;
        if !board.ask(self.decision, Want::Renew) {
            return Err(Doubt::Refused);
        }
        self.schedule(board)
    }

    /// Donne signe de vie si c'est l'heure, et rend celle du suivant : à appeler
    /// au plus tard alors, et dès que les images sont prêtées. **Sans heure,
    /// l'écran est perdu** : le pilote ne saurait plus que le prêt a fini.
    ///
    /// # Errors
    ///
    /// [`Doubt`], comme [`Self::present`].
    pub fn tend(&mut self, board: &mut (impl Registers + Lender + Clock)) -> Result<u64, Doubt> {
        let now = self.tenant().and_then(|()| board.now().ok_or(Doubt::Clock));
        if self.judge(now)? >= self.due {
            self.renew(board)?;
        }
        Ok(self.due)
    }

    /// Ce que `server` décide de `call`, l'heure et le prêt revus **depuis** que
    /// l'appel est arrivé : on a pu être suspendu en l'attendant, et ne plus
    /// rien montrer.
    ///
    /// # Errors
    ///
    /// [`Doubt`], comme [`Self::present`].
    pub fn decide(
        &mut self,
        board: &mut (impl Registers + Lender + Clock),
        server: &mut Server,
        call: &Call,
    ) -> Result<Action, Doubt> {
        self.tend(board)?;
        Ok(server.decide(call))
    }

    /// L'écran est-il encore à ce pilote ?
    const fn tenant(&self) -> Result<(), Doubt> {
        match self.screen {
            Screen::Firmware | Screen::Ours(_) => Ok(()),
            Screen::Doubted | Screen::Lost | Screen::Returned => Err(Doubt::Refused),
        }
    }

    fn schedule(&mut self, clock: &mut impl Clock) -> Result<(), Doubt> {
        let now = clock.now().ok_or(Doubt::Clock)?;
        self.due = now.checked_add(RENEW_NS).ok_or(Doubt::Clock)?;
        Ok(())
    }

    /// Rend l'écran, une fois pour toutes, puis efface nos images si la mémoire
    /// volée est toujours au même endroit : aucune copie de ce pilote n'est plus
    /// en cours. Déjà quitté, ne fait que redemander. Rend [`Self::returned`].
    pub fn leave(&mut self, board: &mut (impl Registers + Lender + Canvas)) -> bool {
        let left = matches!(self.screen, Screen::Lost | Screen::Returned);
        let given = self.abandon(board);
        if !left && self.stays(board) {
            board.wipe();
            board.flush();
        }
        given
    }

    /// Rend l'écran sans toucher aux images : elles n'ont pas pu être
    /// projetées. Rend [`Self::returned`].
    pub fn abandon(&mut self, lender: &mut impl Lender) -> bool {
        if self.screen != Screen::Returned {
            self.screen = Screen::Lost;
        }
        self.ask_back(lender)
    }

    /// Le retour de l'écran du micrologiciel a été confirmé par le gestionnaire,
    /// qui seul l'a vu balayé et a rendu la table ; l'adresse lue ici n'en
    /// dirait rien. Quitté et pas confirmé, l'écran est **perdu** : ce qui se
    /// dessine dans l'image du micrologiciel ne se voit peut-être pas, personne
    /// ne doit y accepter de saisie.
    #[must_use]
    pub fn returned(&self) -> bool {
        self.screen == Screen::Returned
    }

    /// Demande au gestionnaire si l'écran qu'on a quitté est rendu, et le
    /// retient. Rend [`Self::returned`].
    pub fn ask_back(&mut self, lender: &mut impl Lender) -> bool {
        if self.screen == Screen::Lost && lender.ask(self.decision, Want::Return) {
            self.screen = Screen::Returned;
        }
        self.returned()
    }
}

/// Octets de la mémoire où le compositeur compose, à lignes serrées.
const fn canvas(firmware: &Firmware) -> u64 {
    (firmware.width as u64)
        .saturating_mul(4)
        .saturating_mul(firmware.height as u64)
        .div_ceil(PAGE)
        .saturating_mul(PAGE)
}

/// L'image fixe : huit bandes verticales, dans un cadre blanc de quatre
/// pixels. Rien n'y vient de l'écran d'avant : qui regarde sait que c'est
/// la nôtre, et une ligne décalée se voit.
#[must_use]
pub const fn pixel(firmware: &Firmware, x: u32, y: u32) -> u32 {
    const BARS: [u32; 8] = [
        0xFF_FFFF, 0xFF_FF00, 0x00_FFFF, 0x00_FF00, 0xFF_00FF, 0xFF_0000, 0x00_00FF, 0,
    ];
    let Firmware { width, height, .. } = *firmware;
    if x >= width || y >= height {
        return 0;
    }
    let edge = x < 4 || y < 4 || width.saturating_sub(x) <= 4 || height.saturating_sub(y) <= 4;
    let bar = match x.saturating_mul(8).checked_div(width) {
        Some(bar) => bar as usize,
        None => 0,
    };
    if edge || bar >= BARS.len() {
        0xFF_FFFF
    } else {
        #[allow(clippy::indexing_slicing)] // borné juste au-dessus
        BARS[bar]
    }
}
