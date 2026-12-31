//! Every act of the strip by name, to be played on request. They come by themselves too: the gags in turn, the
//! fights with the ads that were blocked, the rest when it happens on the router.

use super::dark::Blow;
use super::world::{Move, News};
use crate::sample::NetState;

/// The gags: the names are the same in and out of the armour where there is one for both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gag {
    Arrive,
    Walk,
    Wave,
    Dance,
    Sleep,
    Rock,
    Code,
    Fish,
    Juggle,
    Moonwalk,
    Hop,
    Spin,
    Trip,
    Surf,
    Cool,
    Train,
    // in the armour only
    Guard,
    Drag,
    Kata,
    Howl,
    Roar,
    Beast,
    Camp,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Play {
    Gag(Gag),
    Train(Move),
    Fight(Blow),
    News(News),
    /// A state of the line, for so many seconds.
    Net(NetState, i64),
    /// A wave of so many ads.
    Ads(u64),
    /// Only the change into the armour.
    Armour,
}

pub struct Act {
    pub title: &'static str,
    /// What there is to see, in one line.
    pub about: &'static str,
    /// In the armour of Berserk mode.
    pub dark: bool,
    pub play: Play,
}

pub struct Group {
    pub title: &'static str,
    pub acts: Vec<Act>,
}

pub fn groups() -> Vec<Group> {
    let group = |title, dark, acts: Vec<(&'static str, &'static str, Play)>| Group { title, acts: acts.into_iter().map(|(title, about, play)| Act { title, about, dark, play }).collect() };
    let news = |title, about, n| (title, about, Play::News(n));
    let gag = |title, about, g| (title, about, Play::Gag(g));
    let record = || News::Score("212 Mbit/s".into());
    vec![
        group(
            "Tux plays",
            false,
            vec![
                gag("Arrives", "Lands with a spaceship, straight from space.", Gag::Arrive),
                gag("Rocks", "Plays a solo on a guitar plugged into an amplifier.", Gag::Rock),
                gag("Dances", "Dances for a while.", Gag::Dance),
                gag("Fishes", "Fishes in the ice. It is not always a fish.", Gag::Fish),
                gag("Codes", "Sits down at a laptop and writes something.", Gag::Code),
                gag("Juggles", "Keeps three balls in the air.", Gag::Juggle),
                gag("Moonwalks", "Walks forwards and moves backwards.", Gag::Moonwalk),
                gag("Surfs", "Rides a wave at the speed of your internet.", Gag::Surf),
                gag("Sleeps", "Takes a nap.", Gag::Sleep),
                gag("Cools down", "Finds the router too warm, and says so.", Gag::Cool),
                gag("Spins", "Turns around and around.", Gag::Spin),
                gag("Hops", "Jumps from place to place.", Gag::Hop),
                gag("Trips", "Falls over. Nobody saw that.", Gag::Trip),
                gag("Waves", "Says hello, sometimes with news of the router.", Gag::Wave),
                gag("Walks", "Goes for a walk along the line.", Gag::Walk),
            ],
        ),
        group(
            "Tux fights",
            false,
            vec![
                ("Snow gun", "Level 1: snowballs, very many of them.", Play::Train(Move::Gun)),
                ("Thunder", "Level 2: asleep, one breath, one flash.", Play::Train(Move::Thunder)),
                ("Launcher", "Level 2: one giant snowball.", Play::Train(Move::Launcher)),
                ("Hollow purple", "Level 3: red and blue make purple.", Play::Train(Move::Purple)),
                ("Dimension slash", "Level 3: a cut through the world itself.", Play::Train(Move::Slash)),
                ("Arise", "Level 4: beaten ads get up and work for Tux.", Play::Train(Move::Arise)),
                ("Gear 5", "Level 4: all in white, and the world is a cartoon.", Play::Train(Move::Gear5)),
                ("The boss", "Level 5: something big comes, and Tux goes over 9000.", Play::Train(Move::Ultimate)),
                ("Berserk", "Level 6: a flood of a hundred ads.", Play::Train(Move::Berserk)),
            ],
        ),
        group(
            "On the router",
            false,
            vec![
                ("A few ads", "What you see when 3 ads were blocked.", Play::Ads(3)),
                ("A wave of ads", "What you see when 40 ads come at once.", Play::Ads(40)),
                ("No internet", "What you see while the internet is down.", Play::Net(NetState::Offline, 14)),
                ("Cable out", "What you see when the cable is pulled out.", Play::Net(NetState::NoUplink, 14)),
                ("State unknown", "What you see when nobody knows if there is internet.", Play::Net(NetState::Unknown, 8)),
                news("It is back", "What you see when the internet works again.", News::Back),
                news("New device", "What you see when a device joins the Wi-Fi.", News::Hello(vec![3])),
                news("Device leaves", "What you see when a device leaves the Wi-Fi.", News::Bye(vec![3])),
                news("Speed record", "What you see when the line was never this fast.", record()),
                news("Level up", "What you see when enough ads were blocked for a level.", News::Level(7)),
            ],
        ),
        group(
            "The Berserker",
            true,
            vec![
                ("Armour on", "Berserk mode begins: the armour closes around Tux.", Play::Armour),
                gag("On guard", "Hands on the sword, eyes on the line.", Gag::Guard),
                gag("Sword practice", "Three blows at nobody.", Gag::Kata),
                gag("Drags the sword", "The sword draws a line of sparks.", Gag::Drag),
                gag("Howls", "Howls at the dark.", Gag::Howl),
                gag("Roars", "Roars, and the ground shakes.", Gag::Roar),
                gag("The beast", "Something else lives in this armour.", Gag::Beast),
                gag("Camp fire", "A fire, a fish, and the sword within reach.", Gag::Camp),
                gag("Walks the line", "Heavy steps, up and down.", Gag::Walk),
                gag("Trains", "Wooden dummies. It will have to do.", Gag::Train),
            ],
        ),
        group(
            "His fights",
            true,
            vec![
                ("Bolts", "The bow on the iron arm, bolt after bolt.", Play::Fight(Blow::Bolts)),
                ("Cleave", "One step, one cut, nothing left standing.", Play::Fight(Blow::Cleave)),
                ("Cannon", "The iron hand folds down. Behind it is a cannon.", Play::Fight(Blow::Blast)),
                ("Whirl", "Round and round, right through them.", Play::Fight(Blow::Whirl)),
                ("Slam", "Up out of the picture, and down again.", Play::Fight(Blow::Slam)),
                ("Rush", "The lights go out. One red eye moves.", Play::Fight(Blow::Rush)),
                ("The apostle", "The big one, with a mouth as big as its hunger.", Play::Fight(Blow::Apostle)),
                ("The hundred", "A hundred of them, and one of him.", Play::Fight(Blow::Berserk)),
                ("A wave of ads", "What Berserk mode does with 60 ads at once.", Play::Ads(60)),
                ("No internet", "The line is cut, and he holds it together.", Play::Net(NetState::Offline, 14)),
                news("New device", "A device joins while the armour is on.", News::Hello(vec![3])),
                news("Speed record", "A record while the armour is on.", record()),
                news("Level up", "A new level while the armour is on.", News::Level(7)),
                news("It is back", "The internet works again while the armour is on.", News::Back),
            ],
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_act_says_what_it_is_in_one_line() {
        let all: Vec<_> = groups().into_iter().flat_map(|g| g.acts).collect();
        assert_eq!(all.len(), 58);
        for a in &all {
            assert!((8..=56).contains(&a.about.len()) && a.about.is_ascii() && a.about.ends_with('.'), "{}: {}", a.title, a.about);
        }
    }
}
