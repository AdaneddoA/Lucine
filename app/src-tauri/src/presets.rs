//! Preset: istantanee dell'aspetto di scheda madre, RAM, tastiera e mouse (effetti, colori, parametri).
//!
//! Si regolano gli effetti nelle pagine dei componenti, poi si salva un preset; più avanti si
//! riapplica con un clic. Stanno in `%LOCALAPPDATA%\Lucine\presets.json`.

use std::{
    collections::BTreeMap,
    fs,
    sync::{Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use crate::{
    engine::{self, EngineState, Look},
    logging::data_dir,
};

const MAX_PRESETS: usize = 60;
const MAX_NAME_CHARS: usize = 40;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub id: String,
    pub name: String,
    pub looks: BTreeMap<String, Look>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Store {
    presets: Vec<Preset>,
}

/// Quello che vede la pagina dei preset.
#[derive(Serialize)]
pub struct PresetList {
    pub presets: Vec<Preset>,
    /// Il preset che coincide con quello che c'è adesso sui componenti (se ce n'è uno).
    pub active: Option<String>,
}

#[derive(Serialize)]
pub struct Applied {
    pub engine: EngineState,
    /// Componenti che non è stato possibile impostare (con il motivo).
    pub skipped: Vec<String>,
    pub list: PresetList,
}

/// Una sola operazione alla volta sul file.
static LOCK: Mutex<()> = Mutex::new(());

fn guard() -> MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(|p| p.into_inner())
}

fn path() -> std::path::PathBuf {
    data_dir().join("presets.json")
}

fn load() -> Store {
    match fs::read_to_string(path()) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
            // Il file rovinato si tiene da parte: non si butta via il lavoro dell'utente.
            tracing::error!("presets.json illeggibile ({e}): lo rinomino in presets.json.rovinato e riparto da zero");
            let _ = fs::rename(path(), path().with_extension("json.rovinato"));
            Store::default()
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Store::default(),
        Err(e) => {
            tracing::warn!("Preset non letti: {e}");
            Store::default()
        }
    }
}

fn save(store: &Store) -> Result<(), String> {
    let path = path();
    let tmp = path.with_extension("json.tmp");
    let text = serde_json::to_string_pretty(store).map_err(|e| e.to_string())?;
    fs::create_dir_all(data_dir()).and_then(|()| fs::write(&tmp, text)).and_then(|()| fs::rename(&tmp, &path)).map_err(|e| format!("preset non salvati: {e}"))
}

fn clean_name(name: &str) -> String {
    name.trim().chars().filter(|c| !c.is_control()).take(MAX_NAME_CHARS).collect::<String>().trim().to_string()
}

fn new_id() -> String {
    let ms = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    format!("p{ms:x}")
}

// ---------------------------------------------------------------------------------------------
// Operazioni sull'elenco (pure, così si provano senza file né motore)
// ---------------------------------------------------------------------------------------------

/// Un nome che non c'è già ("Preset 3").
fn default_name(presets: &[Preset]) -> String {
    (1..)
        .map(|n| format!("Preset {n}"))
        .find(|name| !presets.iter().any(|p| p.name == *name))
        .unwrap_or_else(|| "Preset".into())
}

fn add(presets: &mut Vec<Preset>, name: &str, looks: BTreeMap<String, Look>) -> Result<String, String> {
    if presets.len() >= MAX_PRESETS {
        return Err(format!("troppi preset (il massimo è {MAX_PRESETS}): eliminane qualcuno"));
    }
    let name = clean_name(name);
    let name = if name.is_empty() { default_name(presets) } else { name };
    let mut id = new_id();
    while presets.iter().any(|p| p.id == id) {
        id.push('x');
    }
    presets.push(Preset { id: id.clone(), name, looks });
    Ok(id)
}

fn find<'a>(presets: &'a mut [Preset], id: &str) -> Result<&'a mut Preset, String> {
    presets.iter_mut().find(|p| p.id == id).ok_or_else(|| "preset non trovato".to_string())
}

fn active_of(presets: &[Preset], current: &BTreeMap<String, Look>) -> Option<String> {
    presets.iter().find(|p| !p.looks.is_empty() && p.looks == *current).map(|p| p.id.clone())
}

// ---------------------------------------------------------------------------------------------
// API
// ---------------------------------------------------------------------------------------------

fn list_of(store: &Store) -> PresetList {
    let active = engine::current_looks().ok().and_then(|current| active_of(&store.presets, &current));
    PresetList { presets: store.presets.clone(), active }
}

pub fn list() -> PresetList {
    let _g = guard();
    list_of(&load())
}

/// Salva l'aspetto attuale come nuovo preset (con un nome automatico se non ne viene dato uno).
pub fn save_new(name: &str) -> Result<PresetList, String> {
    let _g = guard();
    let looks = engine::current_looks()?;
    let mut store = load();
    let id = add(&mut store.presets, name, looks)?;
    save(&store)?;
    tracing::info!("Preset creato: {}", store.presets.iter().find(|p| p.id == id).map_or("?", |p| p.name.as_str()));
    Ok(list_of(&store))
}

/// Rimpiazza il contenuto di un preset con l'aspetto attuale (il nome resta).
pub fn overwrite(id: &str) -> Result<PresetList, String> {
    let _g = guard();
    let looks = engine::current_looks()?;
    let mut store = load();
    let p = find(&mut store.presets, id)?;
    p.looks = looks;
    tracing::info!("Preset «{}» sovrascritto", p.name);
    save(&store)?;
    Ok(list_of(&store))
}

pub fn rename(id: &str, name: &str) -> Result<PresetList, String> {
    let _g = guard();
    let name = clean_name(name);
    if name.is_empty() {
        return Err("il nome non può essere vuoto".into());
    }
    let mut store = load();
    find(&mut store.presets, id)?.name = name;
    save(&store)?;
    Ok(list_of(&store))
}

pub fn delete(id: &str) -> Result<PresetList, String> {
    let _g = guard();
    let mut store = load();
    let before = store.presets.len();
    store.presets.retain(|p| p.id != id);
    if store.presets.len() == before {
        return Err("preset non trovato".into());
    }
    save(&store)?;
    tracing::info!("Preset eliminato");
    Ok(list_of(&store))
}

/// Applica un preset a tutti i componenti.
pub fn apply(id: &str) -> Result<Applied, String> {
    let _g = guard();
    let mut store = load();
    let preset = find(&mut store.presets, id)?.clone();
    tracing::info!("Preset «{}»: applico", preset.name);
    let (engine, skipped) = engine::apply_looks(&preset.looks)?;
    Ok(Applied { engine, skipped, list: list_of(&store) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Params;

    fn look(effect: &str, r: u8) -> Look {
        Look { effect: effect.into(), params: Params { color_a: [r, 0, 0], ..Params::default() }, sync: false }
    }

    fn looks(effect: &str) -> BTreeMap<String, Look> {
        BTreeMap::from([("msi-board".to_string(), look(effect, 255)), ("ram".to_string(), look(effect, 10))])
    }

    #[test]
    fn new_presets_get_free_default_names_and_unique_ids() {
        let mut v = Vec::new();
        let a = add(&mut v, "", looks("fire")).unwrap();
        let b = add(&mut v, "   ", looks("fire")).unwrap();
        assert_ne!(a, b);
        assert_eq!((v[0].name.as_str(), v[1].name.as_str()), ("Preset 1", "Preset 2"));
        v.remove(0);
        add(&mut v, "", looks("fire")).unwrap();
        assert_eq!(v[1].name, "Preset 1", "riusa il numero libero");
    }

    #[test]
    fn names_are_trimmed_and_limited() {
        let mut v = Vec::new();
        add(&mut v, &format!("  {}\n", "a".repeat(100)), looks("fire")).unwrap();
        assert_eq!(v[0].name.chars().count(), MAX_NAME_CHARS);
        assert_eq!(clean_name("ci\u{0}ao"), "ciao");
    }

    #[test]
    fn there_is_a_limit_to_the_number_of_presets() {
        let mut v = Vec::new();
        for _ in 0..MAX_PRESETS {
            add(&mut v, "", looks("fire")).unwrap();
        }
        assert!(add(&mut v, "", looks("fire")).is_err());
    }

    #[test]
    fn the_active_preset_is_the_one_equal_to_the_current_look() {
        let mut v = Vec::new();
        let a = add(&mut v, "uno", looks("fire")).unwrap();
        add(&mut v, "due", looks("rainbow")).unwrap();
        assert_eq!(active_of(&v, &looks("fire")), Some(a));
        assert_eq!(active_of(&v, &looks("scanner")), None);
        assert_eq!(active_of(&v, &BTreeMap::new()), None, "un preset vuoto non è mai quello attivo");
        let mut changed = looks("fire");
        changed.get_mut("ram").unwrap().params.speed = 2.0;
        assert_eq!(active_of(&v, &changed), None, "basta un parametro diverso");
    }

    #[test]
    fn unknown_ids_are_reported() {
        let mut v = Vec::new();
        assert!(find(&mut v, "nope").is_err());
    }

    #[test]
    fn presets_survive_a_round_trip_through_json() {
        let mut v = Vec::new();
        add(&mut v, "Serata", looks("fire")).unwrap();
        let text = serde_json::to_string(&Store { presets: v.clone() }).unwrap();
        let back: Store = serde_json::from_str(&text).unwrap();
        assert!(back.presets == v);
        // un file con campi mancanti o vuoto non deve far fallire la lettura
        assert!(serde_json::from_str::<Store>("{}").unwrap().presets.is_empty());
    }
}
