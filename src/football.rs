pub const LEAGUES: &[(&str, &str)] = &[
    ("soccer_epl", "Premier League"),
    ("soccer_efl_champ", "Championship"),
    ("soccer_england_league1", "League One"),
    ("soccer_england_league2", "League Two"),
    ("soccer_uefa_champs_league", "Champions League"),
    ("soccer_uefa_europa_league", "Europa League"),
    ("soccer_uefa_europa_conference_league", "Conference League"),
    ("soccer_spain_la_liga", "La Liga"),
    ("soccer_germany_bundesliga", "Bundesliga"),
];

pub fn league_name(key: &str) -> Option<&'static str> {
    LEAGUES
        .iter()
        .find_map(|&(id, label)| (id == key).then_some(label))
}
