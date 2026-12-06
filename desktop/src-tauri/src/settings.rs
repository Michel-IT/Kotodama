//! Settings persisted in `app_config_dir/settings.json`.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use tauri::{AppHandle, Manager};

/// Serializes writes to disk: saves can be started from background threads
/// (see `lib.rs`); this lock prevents two concurrent writes from overlapping
/// and corrupting the file. Taken with `unwrap_or_else(into_inner)`: a panic in one write must not poison
/// the lock and make every later save of every file fail until the app restarts.
fn io_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Interface language (code, e.g. "it","en","fr"…). Empty = "auto":
    /// on first launch the frontend sets it to the OS language (English fallback).
    pub language: String,
    /// Provider selected at startup (PROVIDERS key on the frontend side).
    pub default_provider: String,
    /// Global accelerator, Tauri/W3C code format (e.g. "Control+Alt+Space" = Ctrl+Alt+Space).
    pub hotkey: String,
    /// Global clipboard monitor enabled.
    pub monitor_enabled: bool,
    /// Start on login.
    pub autostart: bool,
    /// Interface theme: "teal" | "glass" | "flat".
    pub theme: String,
    /// Default recipe (★) used when copying; at startup it also becomes the active one.
    /// Format: "key:<builtin>" or "id:<custom>".
    pub recipe: String,
    /// Last UI state: Length option index.
    pub length: u32,
    /// Last UI state: Tone option index.
    pub tone: u32,
    /// "Risposta" field: 0 = Normale (nothing added), 1 = Solo testo (append answer-only
    /// constraint). Default 1.
    pub resp_fmt: u32,
    /// Always-on-top window (floats above the other windows). Default: on.
    pub always_on_top: bool,
    /// The welcome modal (first launch, privacy + provider boundary) was confirmed
    /// with "don't show again": if true it does not reappear at startup. Default: false.
    pub welcome_ack: bool,
    /// Global shortcuts PER RECIPE: key = "key:<builtin>"/"id:<custom>", value =
    /// W3C accelerator. When pressed -> clipboard flow with THAT recipe (not the default one).
    /// Entries that fail to register (conflicts/invalid) are discarded on save.
    pub recipe_hotkeys: std::collections::HashMap<String, String>,
    /// Which recipes appear in the double right-click menu: key = same reference as `recipe_hotkeys`, value =
    /// false to leave it out. Missing means shown, so a settings file written before this existed shows all.
    #[serde(default)]
    pub recipe_menu: std::collections::HashMap<String, bool>,
    /// Which recipes have their answer read aloud as soon as it arrives: same key, value = true to read. Only
    /// the recipe's own provider is read (`recipe_provider`, or the default one), so several answers to the
    /// same question do not talk over each other.
    /// Missing means off: reading costs a request to the provider, so it is asked for, never assumed.
    #[serde(default)]
    pub recipe_read: std::collections::HashMap<String, bool>,
    /// Which constraints each recipe sends with its prompt (ids: length, tone, resp, f:<field id>). Absent =
    /// the sensible default for that recipe, decided in the interface: a translation carries no length, a
    /// summary no tone, Audio and Neutra none at all.
    #[serde(default)]
    pub recipe_constraints: std::collections::HashMap<String, Vec<String>>,
    /// Provider each recipe uses for inline transforms: key = recipe ref, value = provider key,
    /// empty string or absent = the default one.
    #[serde(default)]
    pub recipe_provider: std::collections::HashMap<String, String>,
    /// Toast notifications per recipe shortcut: key = same as `recipe_hotkeys`, value =
    /// shows the "processing/done/error" toasts for THAT shortcut. Absent = enabled
    /// (default): only whoever explicitly turns off a heavily used recipe drops out of the map.
    pub recipe_notify: std::collections::HashMap<String, bool>,
    /// Kotodama broadcast: use the providers' TEMPORARY/anonymous chat (where supported),
    /// so multi-provider requests do not clog the sites' histories. Default: on.
    pub kt_temp_chats: bool,
    /// Temporary chat PER PROVIDER (key -> enabled). Absent = enabled where supported.
    /// The frontend knows which providers support it; the toggles of the others are disabled.
    pub kt_temp_providers: std::collections::HashMap<String, bool>,
    /// Providers with which a Kotodama broadcast succeeded AT LEAST once (a sign that
    /// the user has an active account there). Used by the frontend to preselect ONLY these
    /// in the "chiedi a tutti" chat, instead of all 8 regardless of login: a broadcast
    /// to a never-authenticated provider still created its webview and ended up on a wall of
    /// login, for nothing. The other providers remain available, the user adds them by hand the
    /// first time.
    pub known_providers: std::collections::HashSet<String>,
    /// Resource saving. Two effects, both with a cost that must stay the user's choice:
    ///  - no hardware acceleration for the webviews (`--disable-gpu`): the GPU process gets lighter
    ///    (measured -30/-50 MB, it does NOT disappear), in exchange drawing moves to the CPU and
    ///    scrolling in long chats can feel less smooth;
    ///  - providers idle for 3 minutes are suspended (`TrySuspend`): their page freezes and returns
    ///    memory, and is woken on first use with a moment's wait.
    /// Default OFF = historic behaviour: nobody gets worse off without asking for it.
    /// Requires an app RESTART: the browser arguments are read by WebView2 once, when it creates its
    /// environment (see `run()`), before any window exists.
    pub low_power: bool,
    /// Double right-click in any program opens the recipe menu (Windows only, see gesture.rs). On by default:
    /// it is the feature's whole point, and the gesture is one no program uses.
    #[serde(default = "default_true")]
    pub gesture_menu: bool,
    /// Global shortcut that opens the page of the LAST provider opened (or the default one when none
    /// was opened yet), from the chat and from inside a provider page. Empty = no shortcut. A settings
    /// file written before this existed has no such field and reads as the default, so nobody's own
    /// choice is ever overwritten.
    pub provider_hotkey: String,
    /// Download the real icon of each provider from its own site (cached on disk). Off = only the disc with the
    /// initials. A settings file written before this existed reads as on.
    #[serde(default = "default_true")]
    pub fetch_provider_icons: bool,
    /// The user has answered the question about downloading provider icons (new install: confirming the
    /// welcome, which says so; existing install: the one-time notice). Nothing is fetched until this is true,
    /// so someone who updates is never opted in silently. A file written before this existed reads as false.
    #[serde(default)]
    pub prov_icons_decided: bool,
    /// User-Agent the provider webviews present to the sites. Empty (the default) = the engine's own,
    /// untouched: Kotodama never disguises itself. Set only by the user, at their own responsibility
    /// (Terms, section 6), and checked by `custom_user_agent_ok`. Read once, when the first provider
    /// tab is created, so a change takes effect after a restart.
    #[serde(default)]
    pub custom_user_agent: String,
    /// The user agreed that Qwen's send may go through the browser's own input pipeline (simulated
    /// Enter) when the page drops the normal one. Off by default; asked the first time it is needed.
    #[serde(default)]
    pub qwen_trusted_input: bool,
    /// The question above has been answered (yes or no): it is not asked again.
    #[serde(default)]
    pub qwen_trusted_input_decided: bool,
    /// Version of the Terms and Conditions the user accepted ("" = none). Only the commands in `terms.rs`
    /// change the `terms_*` fields; `set_settings` keeps them as they are in memory.
    #[serde(default)]
    pub terms_version: String,
    /// When the Terms were accepted (ISO 8601, UTC).
    #[serde(default)]
    pub terms_accepted_at: String,
    /// SHA-256 of the Terms text shown when they were accepted, in the language shown (`terms_lang`).
    #[serde(default)]
    pub terms_hash: String,
    /// Language of the Terms text accepted ("it" or "en").
    #[serde(default)]
    pub terms_lang: String,
    /// Providers the user turned automatic sending on for. Any other provider is opened and used by hand.
    #[serde(default)]
    pub terms_providers: Vec<String>,
    /// Last change of the provider list or withdrawal (ISO 8601, UTC).
    #[serde(default)]
    pub terms_updated_at: String,
    /// Version of the welcome page last answered, accepted or "Continue without automatic sending": the page
    /// is shown at startup again only when the substantial version changes (see `terms::page_answered`).
    #[serde(default)]
    pub terms_seen: String,
    /// The last confirmation of the provider list used the "select all providers" gesture. Evidence only:
    /// `terms_providers` always lists the single providers, never "all".
    #[serde(default)]
    pub terms_bulk: bool,
    /// The `--mcp` server may read the conversation history (Integrations tab). Off by default: an agent reads
    /// nothing of the user's past chats until the user says so.
    #[serde(default)]
    pub mcp_history: bool,
    /// Agents may ask the app to send a prompt to the providers (Integrations tab, "Channel for agents"). Off by
    /// default; even when on, every single send waits for the user's click in the confirmation window.
    #[serde(default)]
    pub agent_channel: bool,
    /// Providers the user unticked for the agent channel (the others follow the Terms). Claude.ai is never in it.
    #[serde(default)]
    pub agent_providers_off: Vec<String>,
}

/// Longest custom User-Agent accepted (real ones are well under 300 characters).
pub const CUSTOM_UA_MAX: usize = 400;

/// A custom User-Agent is accepted only as one line of printable ASCII, at most `CUSTOM_UA_MAX` long.
/// Empty is valid: it means "the engine's own". Header values with control characters or newlines
/// could not be sent anyway, and would let a pasted value smuggle a second header line.
pub fn custom_user_agent_ok(ua: &str) -> bool {
    ua.len() <= CUSTOM_UA_MAX && ua.bytes().all(|b| (0x20..=0x7e).contains(&b))
}

/// Default modifier pair for every built-in shortcut, per platform.
///
/// macOS gets Ctrl+Cmd instead of Ctrl+Alt: on a Mac keyboard Option is a dead-key modifier that
/// composes characters (Opt+C types a cedilla), so Ctrl+Alt+<letter> is both awkward to press and
/// prone to clashing with text input, while Ctrl+Cmd is the free combination Apple leaves to apps.
/// Windows and Linux keep Ctrl+Alt, which is what those users already have.
#[cfg(target_os = "macos")]
pub const DEFAULT_MOD: &str = "Control+Super"; // Super == Command on macOS
#[cfg(not(target_os = "macos"))]
pub const DEFAULT_MOD: &str = "Control+Alt";

/// The modifier every platform used before this split. Only settings still holding EXACTLY these
/// combinations are migrated (see `migrate_platform_hotkeys`).
pub const LEGACY_MOD: &str = "Control+Alt";

/// The shortcuts a fresh install ships with. Also the reference used to tell an untouched default
/// from a user's own choice when migrating (see `migrate_platform_hotkeys`).
pub fn default_hotkey() -> String {
    // The main shortcut cannot be <mod>+Space on macOS: BOTH candidates are taken by the system
    // there -- Ctrl+Cmd+Space opens Emoji & Symbols, and Ctrl+Opt+Space switches input source. K
    // (for Kotodama) is free under Ctrl+Cmd, unlike F/Q/D/Space which macOS already claims.
    // `cfg!` rather than `#[cfg]` on purpose: both arms are compiled on every platform, so a
    // Windows build still type-checks the macOS one.
    let key = if cfg!(target_os = "macos") {
        "KeyK"
    } else {
        "Space"
    };
    format!("{DEFAULT_MOD}+{key}")
}
/// Default shortcut that opens the last provider page: <mod>+P ("provider").
pub fn default_provider_hotkey() -> String {
    format!("{DEFAULT_MOD}+KeyP")
}
pub fn default_recipe_hotkeys() -> std::collections::HashMap<String, String> {
    std::collections::HashMap::from([
        ("key:rephrase".to_string(), format!("{DEFAULT_MOD}+KeyC")),
        ("key:translate".to_string(), format!("{DEFAULT_MOD}+KeyT")),
    ])
}

/// serde default for flags added later: a settings file written before they existed must read as "on".
fn default_true() -> bool {
    true
}

impl Settings {
    /// This provider's sends go to its temporary chat: the global switch is on and its own entry is not off.
    pub fn temp_chat_for(&self, key: &str) -> bool {
        self.kt_temp_chats && self.kt_temp_providers.get(key).copied().unwrap_or(true)
    }
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            language: "".into(), // auto: the frontend detects the OS language on first launch
            default_provider: "openai".into(),
            hotkey: default_hotkey(),
            monitor_enabled: true,
            autostart: true,
            theme: "sumi".into(),
            recipe: "key:neutral".into(),
            length: 0,
            tone: 0,
            resp_fmt: 1, // default "Solo testo": clean, answer-only output
            always_on_top: true,
            welcome_ack: false,
            // Default per-recipe shortcuts (fresh installs): Rephrase = <mod>+C, Translate =
            // <mod>+T, where <mod> is Ctrl+Alt everywhere and Ctrl+Cmd on macOS (see DEFAULT_MOD).
            // Applied via serde container-default when the field is absent from settings.json;
            // users who already set their own keep theirs.
            recipe_hotkeys: default_recipe_hotkeys(),
            recipe_menu: std::collections::HashMap::new(),
            recipe_read: std::collections::HashMap::new(),
            recipe_constraints: std::collections::HashMap::new(),
            recipe_provider: std::collections::HashMap::new(),
            recipe_notify: std::collections::HashMap::new(),
            kt_temp_chats: true,
            kt_temp_providers: std::collections::HashMap::new(),
            known_providers: std::collections::HashSet::new(),
            low_power: false, // hardware acceleration on: no user gets worse off unknowingly
            gesture_menu: true,
            provider_hotkey: default_provider_hotkey(),
            fetch_provider_icons: true,
            prov_icons_decided: false,
            custom_user_agent: String::new(),
            qwen_trusted_input: false,
            qwen_trusted_input_decided: false,
            terms_version: String::new(),
            terms_accepted_at: String::new(),
            terms_hash: String::new(),
            terms_lang: String::new(),
            terms_providers: Vec::new(),
            terms_updated_at: String::new(),
            terms_seen: String::new(),
            terms_bulk: false,
            mcp_history: false,
            agent_channel: false,
            agent_providers_off: Vec::new(),
        }
    }
}

/// Custom recipe created by the user (the built-in ones live in the frontend).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Recipe {
    pub id: String,
    pub name: String,
    pub instruction: String,
}

fn settings_path(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app.path().app_config_dir().map_err(|e| e.to_string())?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join("settings.json"))
}

/// True if `settings.json` already exists -- i.e. NOT a fresh install. Used once at startup to
/// decide whether to force-enable autostart for a brand-new user without touching an existing
/// user's explicit choice (see `lib.rs::setup`).
pub fn exists(app: &AppHandle) -> bool {
    settings_path(app).map(|p| p.exists()).unwrap_or(false)
}

/// Same config directory `app_config_dir()` resolves to, computed WITHOUT an AppHandle.
pub(crate) fn config_dir_early() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join(IDENTIFIER))
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME").map(|h| {
            PathBuf::from(h)
                .join("Library")
                .join("Application Support")
                .join(IDENTIFIER)
        })
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .map(|c| c.join(IDENTIFIER))
    }
}

/// Bundle identifier, i.e. the config folder name (see `tauri.conf.json`).
const IDENTIFIER: &str = env!("APP_IDENTIFIER");

/// Load the settings BEFORE Tauri exists, for the in-memory state that is created ahead of
/// `setup()`.
///
/// Without this the state starts out as `Settings::default()` and only becomes the real thing
/// inside `setup()` -- while the webview is already free to call `get_settings`. Whoever reads in
/// that window gets the DEFAULTS, believes them, and writes them back over the stored choice on its
/// next save. Measured on "always on top": switched off from the tray, then after a restart the
/// tray (built after the load) showed it off correctly while the window stayed on top and the
/// Settings panel showed it on -- the frontend had read the default and persisted it back. A
/// setting must never be readable before it has been loaded.
pub fn load_early() -> Settings {
    let path = config_dir_early().map(|d| d.join("settings.json"));
    let out = path
        .clone()
        .and_then(|p| fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str::<Settings>(&s).ok());
    crate::debug::log(format!(
        "settings load_early: path={path:?} letto={} always_on_top={:?}",
        out.is_some(),
        out.as_ref().map(|s| s.always_on_top)
    ));
    out.unwrap_or_default()
}

/// Load the settings; on error or missing file returns the defaults.
pub fn load(app: &AppHandle) -> Settings {
    settings_path(app)
        .and_then(|p| fs::read_to_string(p).map_err(|e| e.to_string()))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// Moves an install off the shortcuts it inherited from the historic Ctrl+Alt defaults onto the
/// ones this platform now ships (see `DEFAULT_MOD`). In practice: macOS only, since every other
/// platform still defaults to Ctrl+Alt and the function then does nothing.
///
/// Only values still EXACTLY equal to the old default are touched: a combination the user picked
/// themselves is their choice and stays, even if it happens to be a poor one on this platform.
/// Returns true when something changed, so the caller can persist and re-register.
pub fn migrate_platform_hotkeys(s: &mut Settings) -> bool {
    if DEFAULT_MOD == LEGACY_MOD {
        return false; // this platform never moved: nothing to migrate
    }
    let mut changed = false;
    if s.hotkey == format!("{LEGACY_MOD}+Space") {
        s.hotkey = default_hotkey();
        changed = true;
    }
    let fresh = default_recipe_hotkeys();
    for (recipe, legacy_key) in [("key:rephrase", "KeyC"), ("key:translate", "KeyT")] {
        let legacy = format!("{LEGACY_MOD}+{legacy_key}");
        if s.recipe_hotkeys.get(recipe) == Some(&legacy) {
            if let Some(v) = fresh.get(recipe) {
                s.recipe_hotkeys.insert(recipe.to_string(), v.clone());
                changed = true;
            }
        }
    }
    changed
}

/// Save the settings to disk.
pub fn save(app: &AppHandle, s: &Settings) -> Result<(), String> {
    crate::debug::log(format!("settings SAVE: always_on_top={}", s.always_on_top));
    let path = settings_path(app)?;
    let json = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
    let _guard = io_lock().lock().unwrap_or_else(|e| e.into_inner());
    fs::write(path, json).map_err(|e| e.to_string())
}

fn recipes_path(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app.path().app_config_dir().map_err(|e| e.to_string())?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join("recipes.json"))
}

/// Load the custom recipes (empty if missing/error).
pub fn load_recipes(app: &AppHandle) -> Vec<Recipe> {
    recipes_path(app)
        .and_then(|p| fs::read_to_string(p).map_err(|e| e.to_string()))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// Save the custom recipes to disk.
pub fn save_recipes(app: &AppHandle, recipes: &[Recipe]) -> Result<(), String> {
    let path = recipes_path(app)?;
    let json = serde_json::to_string_pretty(recipes).map_err(|e| e.to_string())?;
    let _guard = io_lock().lock().unwrap_or_else(|e| e.into_inner());
    fs::write(path, json).map_err(|e| e.to_string())
}

/// Custom field created by the user (extra section beyond Length/Tone).
/// `value` is the index of the selected option in `options`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Field {
    pub id: String,
    pub label: String,
    pub options: Vec<String>,
    #[serde(default)]
    pub value: u32,
}

fn fields_path(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app.path().app_config_dir().map_err(|e| e.to_string())?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join("fields.json"))
}

/// Load the custom fields (empty if missing/error).
pub fn load_fields(app: &AppHandle) -> Vec<Field> {
    fields_path(app)
        .and_then(|p| fs::read_to_string(p).map_err(|e| e.to_string()))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// A constraint's value. Length, Tone and Answer keep the option's position, because their text comes from the
/// translations and changes with the interface language; the user's own constraints keep the option's text, so
/// removing or moving an option never silently changes the chosen value.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum ConstraintValue {
    Index(u32),
    Text(String),
}

fn yes() -> bool {
    true
}

/// One constraint of one recipe. `kind` is "length", "tone", "resp" (options from the translations) or "field"
/// (the user's own, with `label` and `options`). `on` = sent; off keeps the definition and the values.
/// `shortcut` is what the recipe's shortcut sends, `chat` the last value picked in the chat on that recipe.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RecipeConstraint {
    pub id: String,
    pub kind: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default = "yes")]
    pub on: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut: Option<ConstraintValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<ConstraintValue>,
}

/// A constraint the user created once, offered again under "Your constraints" (a copy, not a link).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SavedConstraint {
    pub label: String,
    #[serde(default)]
    pub options: Vec<String>,
}

/// `recipe-constraints.json`: recipe ref ("key:x" / "id:y") -> its constraints, plus the user's own list.
/// A recipe without an entry carries the default for it (decided by the interface).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct RecipeConstraints {
    #[serde(default)]
    pub recipes: std::collections::HashMap<String, Vec<RecipeConstraint>>,
    #[serde(default)]
    pub mine: Vec<SavedConstraint>,
}

fn recipe_constraints_path(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app.path().app_config_dir().map_err(|e| e.to_string())?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join("recipe-constraints.json"))
}

/// The one-time conversion from the old model: one list of ids per recipe in `settings.json`, the values shared
/// by every recipe (`length`/`tone`/`resp_fmt`, `Field::value`), the custom fields in `fields.json`. Each recipe
/// keeps what it sent; every field becomes a constraint of the recipes that carried it, with today's value as
/// text, and joins "Your constraints". Recipes without a list keep their default. `fields.json` is left on disk.
pub fn convert_constraints(s: &Settings, fields: &[Field]) -> RecipeConstraints {
    let fixed = |kind: &str, v: u32| RecipeConstraint {
        id: kind.to_string(),
        kind: kind.to_string(),
        label: String::new(),
        options: Vec::new(),
        on: true,
        shortcut: None,
        chat: Some(ConstraintValue::Index(v)),
    };
    let mut out = RecipeConstraints::default();
    for (rref, ids) in &s.recipe_constraints {
        let list = ids
            .iter()
            .filter_map(|id| match id.as_str() {
                "length" => Some(fixed("length", s.length)),
                "tone" => Some(fixed("tone", s.tone)),
                "resp" => Some(fixed("resp", s.resp_fmt)),
                _ => {
                    let fid = id.strip_prefix("f:")?;
                    let f = fields.iter().find(|f| f.id == fid)?;
                    if f.options.is_empty() {
                        return None;
                    }
                    let v = f.options[(f.value as usize).min(f.options.len() - 1)].clone();
                    Some(RecipeConstraint {
                        id: f.id.clone(),
                        kind: "field".into(),
                        label: f.label.clone(),
                        options: f.options.clone(),
                        on: true,
                        shortcut: None,
                        chat: Some(ConstraintValue::Text(v)),
                    })
                }
            })
            .collect();
        out.recipes.insert(rref.clone(), list);
    }
    for f in fields {
        if f.label.trim().is_empty()
            || f.options.is_empty()
            || out.mine.iter().any(|m| m.label == f.label)
        {
            continue;
        }
        out.mine.push(SavedConstraint {
            label: f.label.clone(),
            options: f.options.clone(),
        });
    }
    out
}

/// Loads the recipes' constraints. On the first start with this model the file is missing: it is built from
/// the old one (`convert_constraints`) and written, so the conversion happens once.
/// Err when the file is there but cannot be read now: the interface then must not save over it.
pub fn load_recipe_constraints(app: &AppHandle, s: &Settings) -> Result<RecipeConstraints, String> {
    let path = recipe_constraints_path(app)?;
    match fs::read_to_string(&path) {
        Ok(txt) => match serde_json::from_str(&txt) {
            Ok(rc) => return Ok(rc),
            // a damaged file is kept aside, never overwritten: the user's lists may still be recovered from it
            Err(e) => {
                let _ = fs::rename(&path, path.with_extension("bad.json"));
                crate::debug::log(format!(
                    "recipe-constraints.json invalid ({e}): kept as .bad.json, rebuilt from the old model"
                ));
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            crate::debug::log(format!("recipe-constraints.json not readable: {e}"));
            return Err(e.to_string());
        }
    }
    let rc = convert_constraints(s, &load_fields(app));
    let _ = save_recipe_constraints(app, &rc);
    Ok(rc)
}

/// Saves the recipes' constraints to disk.
pub fn save_recipe_constraints(app: &AppHandle, rc: &RecipeConstraints) -> Result<(), String> {
    let path = recipe_constraints_path(app)?;
    let json = serde_json::to_string_pretty(rc).map_err(|e| e.to_string())?;
    let _guard = io_lock().lock().unwrap_or_else(|e| e.into_inner());
    fs::write(path, json).map_err(|e| e.to_string())
}

fn kt_sessions_path(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app.path().app_config_dir().map_err(|e| e.to_string())?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join("kotodama-sessions.json"))
}

/// Load the Kotodama meta-chat sessions ('[]' if missing/error). The payload is opaque
/// (owned and versioned by the frontend), so it stays a raw JSON value on this side.
pub fn load_kt_sessions(app: &AppHandle) -> serde_json::Value {
    let Ok(path) = kt_sessions_path(app) else { return serde_json::Value::Array(Vec::new()) };
    let parse = |p: &std::path::Path| -> Option<serde_json::Value> {
        let v: serde_json::Value = serde_json::from_str(&fs::read_to_string(p).ok()?).ok()?;
        v.is_array().then_some(v)
    };
    // A file that cannot be read or parsed (a write cut short, a restore of the wrong file) must not make the whole
    // history vanish: the newest daily copy is read instead.
    parse(&path)
        .or_else(|| kt_backups(&path).into_iter().rev().find_map(|b| parse(&b)))
        .unwrap_or_else(|| serde_json::Value::Array(Vec::new()))
}

/// How many daily copies of the history are kept.
const KT_BACKUPS_KEPT: usize = 7;

/// The daily copies of the history, oldest first (the name carries the day number, zero padded).
fn kt_backups(path: &std::path::Path) -> Vec<PathBuf> {
    let Some(dir) = path.parent().map(|d| d.join("history-backup")) else { return Vec::new() };
    let mut v: Vec<PathBuf> = fs::read_dir(dir)
        .map(|r| r.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.extension().map_or(false, |x| x == "json")).collect())
        .unwrap_or_default();
    v.sort();
    v
}

/// Writes `data` beside `path` and renames it over: a crash or a full disk in the middle of the write leaves the
/// previous file whole instead of a truncated one.
fn write_atomic(path: &std::path::Path, data: &str) -> Result<(), String> {
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, data).map_err(|e| e.to_string())?;
    // An antivirus or an indexer can hold the old file for a moment: a few short retries before giving up, so the
    // user is not told about a lock that lasts a fraction of a second.
    let mut last = String::new();
    for attempt in 0..4 {
        match fs::rename(&tmp, path) {
            Ok(()) => return Ok(()),
            Err(e) => last = e.to_string(),
        }
        if attempt < 3 {
            std::thread::sleep(std::time::Duration::from_millis(60));
        }
    }
    let _ = fs::remove_file(&tmp);
    Err(last)
}

/// Once a day, before the first save over it, keeps a copy of the history file as it stands (best-effort: a copy
/// that fails never stops the save). The last `KT_BACKUPS_KEPT` days are kept.
fn kt_daily_backup(path: &std::path::Path) {
    if !path.is_file() {
        return;
    }
    let day = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() / 86400)
        .unwrap_or(0);
    let Some(dir) = path.parent().map(|d| d.join("history-backup")) else { return };
    let copy = dir.join(format!("kotodama-sessions-{day:06}.json"));
    if copy.exists() || fs::create_dir_all(&dir).is_err() {
        return;
    }
    if fs::copy(path, &copy).is_ok() {
        let all = kt_backups(path);
        for old in all.iter().take(all.len().saturating_sub(KT_BACKUPS_KEPT)) {
            let _ = fs::remove_file(old);
        }
    }
}

/// Save the Kotodama meta-chat sessions to disk.
pub fn save_kt_sessions(app: &AppHandle, sessions: &serde_json::Value) -> Result<(), String> {
    let path = kt_sessions_path(app)?;
    let json = serde_json::to_string(sessions).map_err(|e| e.to_string())?; // compact: can be large
    let _guard = io_lock().lock().unwrap_or_else(|e| e.into_inner());
    kt_daily_backup(&path);
    write_atomic(&path, &json)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The custom User-Agent: empty is the default, one printable ASCII line up to the cap passes,
    /// anything with a newline, a control character, non-ASCII text or over the cap is refused.
    #[test]
    fn custom_user_agent_is_one_printable_ascii_line() {
        assert!(custom_user_agent_ok(""));
        assert!(custom_user_agent_ok("ProgramName/1.0 (system) Engine/2.0"));
        assert!(custom_user_agent_ok(&"a".repeat(CUSTOM_UA_MAX)));
        assert!(!custom_user_agent_ok(&"a".repeat(CUSTOM_UA_MAX + 1)));
        assert!(!custom_user_agent_ok("Name/1.0\r\nX-Other: 1"));
        assert!(!custom_user_agent_ok("Name/1.0\tTab"));
        assert!(!custom_user_agent_ok("Nome/1.0 (perch\u{e9})"));
        let s: Settings = serde_json::from_str("{}").unwrap();
        assert!(s.custom_user_agent.is_empty() && !s.qwen_trusted_input && !s.qwen_trusted_input_decided);
    }

    /// A settings file from before the Terms existed reads as "no consent, page never answered": whoever
    /// updates sees the page once, and automatic sending stays off until they accept.
    #[test]
    fn old_settings_have_no_consent() {
        let s: Settings = serde_json::from_str(r#"{"welcome_ack":true}"#).unwrap();
        assert!(s.welcome_ack && s.terms_version.is_empty() && s.terms_seen.is_empty() && s.terms_providers.is_empty());
    }

    #[test]
    fn history_is_written_whole_and_copied_once_a_day() {
        let dir = std::env::temp_dir().join(format!("koto-hist-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("kotodama-sessions.json");
        write_atomic(&path, "[1]").unwrap();
        kt_daily_backup(&path);
        write_atomic(&path, "[1,2]").unwrap();
        kt_daily_backup(&path); // same day: the first copy stays
        let copies = kt_backups(&path);
        assert_eq!(copies.len(), 1);
        assert_eq!(fs::read_to_string(&copies[0]).unwrap(), "[1]");
        assert_eq!(fs::read_to_string(&path).unwrap(), "[1,2]");
        assert!(!dir.join("kotodama-sessions.json.tmp").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    /// The shipped shortcuts must follow the platform: macOS on Ctrl+Cmd (Option is a dead-key
    /// modifier there and Ctrl+Alt+Space is the system input-source switcher), everyone else on
    /// the historic Ctrl+Alt.
    #[test]
    fn defaults_follow_the_platform() {
        let r = default_recipe_hotkeys();
        if cfg!(target_os = "macos") {
            assert_eq!(DEFAULT_MOD, "Control+Super");
            assert_eq!(default_hotkey(), "Control+Super+KeyK");
            assert_eq!(r["key:rephrase"], "Control+Super+KeyC");
            assert_eq!(r["key:translate"], "Control+Super+KeyT");
        } else {
            assert_eq!(DEFAULT_MOD, "Control+Alt");
            assert_eq!(default_hotkey(), "Control+Alt+Space");
            assert_eq!(r["key:rephrase"], "Control+Alt+KeyC");
            assert_eq!(r["key:translate"], "Control+Alt+KeyT");
        }
    }

    /// The old model to the new one: each recipe keeps the constraints it sent, in order, with today's
    /// values (a field's as text); a field nobody carried still joins "Your constraints"; a recipe with no
    /// list stays absent, so it keeps its default; a field id that no longer exists is dropped.
    #[test]
    fn conversion_keeps_what_each_recipe_sent() {
        let mut s = Settings::default();
        s.length = 2;
        s.tone = 1;
        s.resp_fmt = 0;
        s.recipe_constraints.insert(
            "key:translate".into(),
            vec!["f:lang".into(), "tone".into(), "f:gone".into()],
        );
        s.recipe_constraints.insert("id:mine".into(), vec![]);
        let fields = vec![
            Field {
                id: "lang".into(),
                label: "Lingua".into(),
                options: vec!["Inglese".into(), "Italiano".into()],
                value: 1,
            },
            Field {
                id: "dest".into(),
                label: "Destinatario".into(),
                options: vec!["Cliente".into()],
                value: 7,
            },
        ];

        let rc = convert_constraints(&s, &fields);

        let tr = &rc.recipes["key:translate"];
        assert_eq!(tr.len(), 2);
        assert_eq!(
            (tr[0].kind.as_str(), tr[0].label.as_str()),
            ("field", "Lingua")
        );
        assert_eq!(tr[0].chat, Some(ConstraintValue::Text("Italiano".into())));
        assert_eq!(
            (tr[1].kind.as_str(), tr[1].chat.clone()),
            ("tone", Some(ConstraintValue::Index(1)))
        );
        assert!(rc.recipes["id:mine"].is_empty());
        assert!(!rc.recipes.contains_key("key:rephrase"));
        assert_eq!(
            rc.mine.iter().map(|m| m.label.as_str()).collect::<Vec<_>>(),
            ["Lingua", "Destinatario"]
        );

        // round trip: an index stays a number, a text stays a string
        let back: RecipeConstraints =
            serde_json::from_str(&serde_json::to_string(&rc).unwrap()).unwrap();
        assert_eq!(back, rc);
    }

    /// A settings file from before the provider shortcut existed gets the default; one that has it
    /// (even emptied on purpose) keeps its own value.
    #[test]
    fn provider_hotkey_default_never_overwrites_a_choice() {
        let old: Settings = serde_json::from_str(r#"{"language":"it"}"#).unwrap();
        assert_eq!(old.provider_hotkey, default_provider_hotkey());
        let mine: Settings = serde_json::from_str(r#"{"provider_hotkey":"Control+Shift+F9"}"#).unwrap();
        assert_eq!(mine.provider_hotkey, "Control+Shift+F9");
        let none: Settings = serde_json::from_str(r#"{"provider_hotkey":""}"#).unwrap();
        assert_eq!(none.provider_hotkey, "");
    }

    /// The migration moves what the install merely inherited, and nothing the user chose. Off
    /// macOS it must not move anything at all.
    #[test]
    fn migration_moves_only_untouched_defaults() {
        let mut s = Settings::default();
        s.hotkey = "Control+Alt+Space".into();
        s.recipe_hotkeys
            .insert("key:rephrase".into(), "Control+Alt+KeyC".into());
        s.recipe_hotkeys
            .insert("key:translate".into(), "Control+Shift+F9".into()); // the user's own choice

        let changed = migrate_platform_hotkeys(&mut s);

        assert_eq!(changed, cfg!(target_os = "macos"));
        assert_eq!(s.hotkey, default_hotkey());
        assert_eq!(
            s.recipe_hotkeys["key:rephrase"],
            default_recipe_hotkeys()["key:rephrase"]
        );
        assert_eq!(s.recipe_hotkeys["key:translate"], "Control+Shift+F9");
    }
}
