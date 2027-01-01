// OmniDeck — write a change into config.toml without touching the rest of it.
//
// config.toml belongs to the user: comments, keys we do not know (a newer build's, a typo they
// still want to find) and values we do not accept must survive every save, and a save happens on
// each app launch. So a save never writes our copy of the file back. It compares the config
// before and after the change and edits exactly those keys in the file's own text.
use crate::apps::App;
use crate::config::Config;
use toml::{Table as Plain, Value as PlainValue};
use toml_edit::{Array, ArrayOfTables, Document, Item, Table, TableLike, Value};

/// `text` with the difference between `before` and `after` applied. `before` must be `text` as
/// loaded: apps are matched by position, because a tile's id is not always in the file.
pub fn apply(text: &str, before: &Config, after: &Config) -> Result<String, String> {
    let mut doc: Document = text.parse().map_err(|e| format!("config.toml: {e}"))?;
    let plain = |c: &Config| {
        let mut t = Plain::try_from(c).map_err(|e| e.to_string())?;
        t.remove("apps");
        Ok::<_, String>(t)
    };
    edit_table(doc.as_table_mut(), &plain(before)?, &plain(after)?)?;
    edit_apps(&mut doc, &before.apps, &after.apps)?;
    keep_ids(&mut doc, &after.apps)?;
    let out = doc.to_string();
    // The load path refuses to replace a file it cannot read, so writing one would block every
    // later save until the user repairs it by hand.
    toml::from_str::<Config>(&out).map_err(|e| format!("not saved, config.toml would break: {e}"))?;
    Ok(out)
}

fn edit_table(doc: &mut dyn TableLike, before: &Plain, after: &Plain) -> Result<(), String> {
    for (key, new) in after {
        let old = before.get(key);
        if old == Some(new) {
            continue;
        }
        if let PlainValue::Table(new) = new {
            let old = old.and_then(|o| o.as_table()).cloned().unwrap_or_default();
            let item = doc.entry(key).or_insert(toml_edit::table());
            let table = item.as_table_like_mut().ok_or(format!("config.toml: {key} is no table"))?;
            edit_table(table, &old, new)?;
            continue;
        }
        if let (Some(list), Some(Item::Value(Value::Array(array)))) = (strings(new), doc.get_mut(key)) {
            set_list(array, &list);
            continue;
        }
        let mut value = to_value(new)?;
        if let Some(Item::Value(old)) = doc.get(key) {
            *value.decor_mut() = old.decor().clone(); // the comment behind it
        }
        match doc.get_mut(key) {
            Some(item) => *item = Item::Value(value), // in place: the comment above it stays
            None => drop(doc.insert(key, Item::Value(value))),
        }
    }
    for key in before.keys().filter(|k| !after.contains_key(*k)) {
        doc.remove(key);
    }
    Ok(())
}

fn to_value(v: impl serde::Serialize) -> Result<Value, String> {
    v.serialize(toml_edit::ser::ValueSerializer::new()).map_err(|e| e.to_string())
}

/// The strings of a list that holds nothing else.
fn strings(v: &PlainValue) -> Option<Vec<&str>> {
    v.as_array()?.iter().map(|s| s.as_str()).collect()
}

/// Make `array` hold `want`, on one line or one entry per line as it was. A comment next to or
/// above an entry moves with it and goes when the entry goes: ids are often bare numbers, and
/// `"steam:413150", # Stardew Valley` must not end up beside another game.
fn set_list(array: &mut Array, want: &[&str]) {
    // The text around the entries: gaps[i] stands before entry i, the last one before the `]`.
    // Its first line, up to the line break, belongs to the entry before it.
    let text = |s: Option<&toml_edit::RawString>| s.and_then(|s| s.as_str()).unwrap_or("").to_string();
    let mut gaps = vec![String::new()];
    for v in array.iter() {
        *gaps.last_mut().unwrap() += &text(v.decor().prefix());
        gaps.push(text(v.decor().suffix()));
    }
    *gaps.last_mut().unwrap() += &text(Some(array.trailing()));
    let one_per_line = gaps.iter().any(|g| g.contains('\n'));
    let indent = gaps[0].rsplit_once('\n').map_or("    ", |(_, i)| i).to_string();
    let lines_above = |g: &str| match g.split_once('\n') {
        Some((_, rest)) => rest.rsplit_once('\n').map_or("", |(lines, _)| lines).to_string(),
        None => String::new(),
    };
    let entries: Vec<(Value, String, String)> = array
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let beside = gaps[i + 1].split('\n').next().unwrap_or("").trim().to_string();
            (v.clone(), lines_above(&gaps[i]), beside)
        })
        .collect();
    let first_line = gaps[0].split('\n').next().unwrap_or("").trim_end().to_string();
    let below = lines_above(&gaps[array.len()]);

    array.clear();
    let mut before = first_line;
    for (i, id) in want.iter().enumerate() {
        let known = entries.iter().find(|(v, ..)| v.as_str() == Some(id));
        let (mut value, above, beside) = known.cloned().unwrap_or(((*id).into(), String::new(), String::new()));
        let prefix = if one_per_line {
            let above = if above.is_empty() { above } else { format!("\n{above}") };
            format!("{before}{above}\n{indent}")
        } else {
            (if i == 0 { "" } else { " " }).into()
        };
        *value.decor_mut() = toml_edit::Decor::new(prefix, "");
        array.push_formatted(value);
        before = if beside.is_empty() { beside } else { format!(" {beside}") };
    }
    array.set_trailing_comma(one_per_line && !want.is_empty());
    array.set_trailing(match (one_per_line, below.is_empty()) {
        (false, _) => String::new(),
        (true, true) => format!("{before}\n"),
        (true, false) => format!("{before}\n{below}\n"),
    });
}

/// Add, remove and change `[[apps]]` tiles. The others stay as they are written.
fn edit_apps(doc: &mut Document, before: &[App], after: &[App]) -> Result<(), String> {
    let has = |list: &[App], id: &str| list.iter().any(|a| a.id == id);
    let removed: Vec<usize> = (0..before.len()).filter(|&i| !has(after, &before[i].id)).collect();
    let added: Vec<&App> = after.iter().filter(|a| !has(before, &a.id)).collect();
    let changed: Vec<(usize, &App)> = (0..before.len())
        .filter_map(|i| {
            // Two hand-written tiles may share an id: the second is the second.
            let nth = before[..i].iter().filter(|a| a.id == before[i].id).count();
            Some((i, after.iter().filter(|a| a.id == before[i].id).nth(nth)?))
        })
        .filter(|&(i, now)| now != &before[i])
        .collect();
    for (i, now) in changed {
        let tile = tile_at(doc, i).ok_or("config.toml: apps is no list of tables")?;
        let plain = |a: &App| Plain::try_from(a).map_err(|e| e.to_string());
        edit_table(tile, &plain(&before[i])?, &plain(now)?)?;
    }
    if removed.is_empty() && added.is_empty() {
        return Ok(());
    }
    // `apps = [{ ... }]` is as valid as `[[apps]]`. Only an empty one is replaced.
    if let Some(Item::Value(Value::Array(inline))) = doc.get_mut("apps").filter(|_| !before.is_empty()) {
        for i in removed.into_iter().rev() {
            inline.remove(i);
        }
        for app in added {
            inline.push(to_value(app)?);
        }
        return Ok(());
    }
    if doc.get("apps").and_then(Item::as_array_of_tables).is_none() {
        doc.insert("apps", Item::ArrayOfTables(ArrayOfTables::new()));
    }
    let mut orphaned = String::new();
    let tables = doc["apps"].as_array_of_tables_mut().ok_or("config.toml: apps is no list of tables")?;
    for i in removed.into_iter().rev() {
        // A comment right above the tile is about the tile. One with an empty line in between is
        // a heading for what follows, so it moves on to the next tile.
        let heading = tables.get(i).and_then(heading_above).unwrap_or_default();
        tables.remove(i);
        match tables.get_mut(i) {
            Some(next) => {
                let own = next.decor().prefix().and_then(|p| p.as_str()).unwrap_or("").to_string();
                next.decor_mut().set_prefix(heading + &own);
            }
            None => orphaned = heading + &orphaned,
        }
    }
    for app in added {
        let mut table: Table = toml_edit::ser::to_document(app).map_err(|e| e.to_string())?.as_table().clone();
        table.decor_mut().set_prefix("\n");
        tables.push(table);
    }
    if !orphaned.is_empty() {
        doc.set_trailing(orphaned + doc.trailing().as_str().unwrap_or(""));
    }
    Ok(())
}

/// A tile without an `id`, or with one that another has too, gets its id from its name and the tiles
/// above it. When one of those goes, that would be a different id at the next start, and its star
/// and its place in the recent apps would be lost. So such a tile gets the id it has written down.
fn keep_ids(doc: &mut Document, apps: &[App]) -> Result<(), String> {
    // Writing one down can free an id that a tile above would take then, so look again after it.
    for _ in 0..=apps.len() {
        let mut read = toml::from_str::<Config>(&doc.to_string()).map_err(|e| format!("not saved, config.toml would break: {e}"))?;
        crate::apps::normalize(&mut read.apps);
        let mut same = true;
        for (i, app) in apps.iter().enumerate() {
            if read.apps.get(i).is_none_or(|r| r.id == app.id) {
                continue;
            }
            let Some(tile) = tile_at(doc, i) else { continue };
            let mut id = Value::from(app.id.as_str());
            if let Some(old) = tile.get("id").and_then(Item::as_value) {
                *id.decor_mut() = old.decor().clone(); // the comment behind it
            }
            tile.insert("id", Item::Value(id));
            same = false;
        }
        if same { break; }
    }
    Ok(())
}

/// Tile number `i` of the file, written as `[[apps]]` or as `apps = [{ ... }]`.
fn tile_at(doc: &mut Document, i: usize) -> Option<&mut dyn TableLike> {
    match doc.get_mut("apps")? {
        Item::ArrayOfTables(tables) => tables.get_mut(i).map(|t| t as _),
        Item::Value(Value::Array(inline)) => inline.get_mut(i)?.as_inline_table_mut().map(|t| t as _),
        _ => None,
    }
}

fn heading_above(table: &Table) -> Option<String> {
    let (heading, _) = table.decor().prefix()?.as_str()?.rsplit_once("\n\n")?;
    heading.contains('#').then(|| format!("{heading}\n"))
}

#[cfg(test)]
mod tests {
    use super::apply;
    use crate::config::Config;

    /// Load `text`, change it, and return the new text.
    fn edit(text: &str, change: impl FnOnce(&mut Config)) -> String {
        let before: Config = toml::from_str(text).unwrap();
        let mut after = before.clone();
        change(&mut after);
        apply(text, &before, &after).unwrap()
    }

    fn app(id: &str) -> crate::apps::App {
        let text = format!("id = \"{id}\"\nname = \"N\"\nicon = \"i\"\nexec = [\"x\"]\naccent = \"#fff\"\n");
        toml::from_str(&text).unwrap()
    }

    #[test]
    fn no_change_is_no_change() {
        let odd = "favorites=['a' ,\"b\"]\n\n\n[ settings ]\nsort='recent'#x\n  bg_blur = 1e0\n#end";
        assert_eq!(edit(odd, |_| {}), odd);
    }

    #[test]
    fn list_entries_keep_their_own_comments() {
        let text = "favorites = [ # by hand\n  \"a\", # Hades\n  # for the kids\n  \"b\", # Unpacking\n  \"c\" # last\n  # more to come\n]\n";
        assert_eq!(
            edit(text, |c| c.favorites.push("d".into())),
            "favorites = [ # by hand\n  \"a\", # Hades\n  # for the kids\n  \"b\", # Unpacking\n  \"c\", # last\n  \"d\",\n  # more to come\n]\n"
        );
        assert_eq!(
            edit(text, |c| c.favorites.retain(|f| f != "b")),
            "favorites = [ # by hand\n  \"a\", # Hades\n  \"c\", # last\n  # more to come\n]\n"
        );
        assert_eq!(
            edit(text, |c| c.favorites.retain(|f| f == "b")),
            "favorites = [ # by hand\n  # for the kids\n  \"b\", # Unpacking\n  # more to come\n]\n"
        );
        // Moved to the front, as a launch does with the recents.
        assert_eq!(
            edit("recent_apps = [\n    \"a\", # A\n    \"b\", # B\n]\n", |c| c.recent_apps.reverse()),
            "recent_apps = [\n    \"b\", # B\n    \"a\", # A\n]\n"
        );
    }

    #[test]
    fn lists_stay_on_one_line_if_they_were() {
        let text = "favorites = [\"a\", \"b\"] # mine\n";
        assert_eq!(edit(text, |c| c.favorites.push("c".into())), "favorites = [\"a\", \"b\", \"c\"] # mine\n");
        assert_eq!(edit(text, |c| c.favorites.clear()), "favorites = [] # mine\n");
        assert_eq!(edit("favorites = []\n", |c| c.favorites.push("c".into())), "favorites = [\"c\"]\n");
    }

    #[test]
    fn works_with_every_way_to_write_a_section() {
        let sort = |c: &mut Config| c.settings.sort = "recent".into();
        assert_eq!(edit("settings = { grid_columns = 9 }\n", sort), "settings = { grid_columns = 9 , sort = \"recent\" }\n");
        assert_eq!(edit("settings.grid_columns = 9\n", sort), "settings.grid_columns = 9\nsettings.sort = \"recent\"\n");
        let missing = edit("# nothing yet\n", sort);
        assert!(missing.contains("# nothing yet") && missing.contains("[settings]\nsort = \"recent\""), "{missing}");
    }

    const TILES: &str = "[[apps]]\nid = \"a\"\nname = \"A\"\nicon = \"i\"\nexec = [\"x\"]\naccent = \"#fff\"\n\n# --- streaming ---\n\n# mine\n[[apps]]\nid = \"b\"\nname = \"B\"\nicon = \"i\"\nexec = [\"x\"]\naccent = \"#fff\"\n\n[[apps]]\nid = \"c\"\nname = \"C\"\nicon = \"i\"\nexec = [\"x\"] # c\naccent = \"#fff\"\n\n[remote]\nport = 80 # we use 8777 instead, but it is theirs\n";

    #[test]
    fn removing_a_tile_leaves_the_others_and_the_headings() {
        let out = edit(TILES, |c| c.apps.retain(|a| a.id != "b"));
        let b = "# mine\n[[apps]]\nid = \"b\"\nname = \"B\"\nicon = \"i\"\nexec = [\"x\"]\naccent = \"#fff\"\n\n";
        assert_eq!(out, TILES.replace(b, ""));
        // The heading survives its last tile too.
        let out = edit(TILES, |c| c.apps.retain(|a| a.id == "a"));
        assert!(out.contains("# --- streaming ---") && !out.contains("# mine"), "{out}");
        let none: Config = toml::from_str(&edit(TILES, |c| c.apps.clear())).unwrap();
        assert!(none.apps.is_empty());
    }

    /// Its id comes from its name and the tiles above it. The star and the recent apps know it by that.
    #[test]
    fn a_tile_keeps_its_id_when_another_of_its_name_goes() {
        let loaded = |text: &str| {
            let mut c: Config = toml::from_str(text).unwrap();
            crate::apps::normalize(&mut c.apps);
            c
        };
        let tile = |line: &str, exec: &str| format!("[[apps]]\n{line}name = \"Kodi\" # mine\nexec = [\"{exec}\"]\n");
        let ids = |c: &Config| c.apps.iter().map(|a| format!("{} {}", a.id, a.exec[0])).collect::<Vec<_>>();
        for id in ["", "id = \"kodi\"\n"] {
            let text = format!("favorites = [\"kodi-2\"]\n{}{}{}", tile(id, "a"), tile(id, "b"), tile(id, "c"));
            let before = loaded(&text);
            assert_eq!(ids(&before), ["kodi a", "kodi-2 b", "kodi-3 c"]);
            let mut after = before.clone();
            after.apps.retain(|a| a.id != "kodi");
            let out = apply(&text, &before, &after).unwrap();
            assert_eq!(ids(&loaded(&out)), ["kodi-2 b", "kodi-3 c"], "{out}");
            assert_eq!(out.matches("# mine").count(), 2, "{out}");
            // Nothing is written for tiles that keep their id anyway.
            let mut last_gone = before.clone();
            last_gone.apps.pop();
            assert!(!apply(&text, &before, &last_gone).unwrap().contains("kodi-2\"\n"), "{text}");
        }
    }

    /// The last "kodi" gets its id written down, and that frees the one the first would take then.
    #[test]
    fn a_tile_keeps_its_id_when_one_below_gets_its_own() {
        let loaded = |text: &str| {
            let mut c: Config = toml::from_str(text).unwrap();
            crate::apps::normalize(&mut c.apps);
            c
        };
        let ids = |c: &Config| c.apps.iter().map(|a| a.id.clone()).collect::<Vec<_>>();
        let tile = |line: &str| format!("[[apps]]\n{line}name = \"Kodi\"\nexec = [\"a\"]\n");
        let text = tile("") + &tile("id = \"kodi\"\n") + &tile("id = \"kodi\"\n");
        let before = loaded(&text);
        assert_eq!(ids(&before), ["kodi-2", "kodi", "kodi-3"]);
        let mut after = before.clone();
        after.apps.remove(1);
        let out = apply(&text, &before, &after).unwrap();
        assert_eq!(ids(&loaded(&out)), ["kodi-2", "kodi-3"], "{out}");
    }

    #[test]
    fn changing_a_tile_touches_only_that_key() {
        use crate::enhance::Enhancement;
        let set = |c: &mut Config, mode| c.apps[2].enhancement = Some(mode);
        let auto = edit(TILES, |c| set(c, Enhancement::Auto));
        let c = "exec = [\"x\"] # c\naccent = \"#fff\"\n";
        assert_eq!(auto, TILES.replace(c, &format!("{c}enhancement = \"auto\"\n")));
        assert_eq!(edit(&auto, |c| set(c, Enhancement::Fsr)), auto.replace("\"auto\"", "\"fsr\""));
        let inline = "apps = [{ id = \"a\", name = \"A\", icon = \"i\", exec = [\"x\"], accent = \"#fff\" }] # mine\n";
        let out = edit(inline, |c| c.apps[0].enhancement = Some(Enhancement::Nis));
        let c: Config = toml::from_str(&out).unwrap();
        assert_eq!(c.apps[0].enhancement, Some(Enhancement::Nis), "{out}");
        assert!(out.ends_with("# mine\n"), "{out}");
    }

    #[test]
    fn adding_a_tile_puts_it_behind_the_others() {
        let out = edit(TILES, |c| c.apps.push(app("new")));
        let new = "\n[[apps]]\nid = \"new\"\nname = \"N\"\nicon = \"i\"\nexec = [\"x\"]\naccent = \"#fff\"\ncategory = \"\"\n";
        assert_eq!(out, TILES.replace("\n[remote]", &format!("{new}\n[remote]")));
        for empty in ["", "apps = []\n", "[settings]\nsort = \"alpha\"\n"] {
            let c: Config = toml::from_str(&edit(empty, |c| c.apps.push(app("new")))).unwrap();
            assert_eq!(c.apps.len(), 1, "{empty:?}");
        }
        let inline = "apps = [{ id = \"a\", name = \"A\", icon = \"i\", exec = [\"x\"], accent = \"#fff\" }]\n";
        let out = edit(inline, |c| c.apps[0] = app("b"));
        let c: Config = toml::from_str(&out).unwrap();
        assert_eq!((c.apps.len(), c.apps[0].id.as_str()), (1, "b"), "{out}");
    }
}
