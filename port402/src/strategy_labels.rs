//! Presentation metadata is keyed by generation, source and the actual catalogue ID.
//! An alias is never a filename or an input to a command, recipe or digest.
use super::{cache, favorite, results, toggle};
use crate::{share, zapret};
use serde_json::{Value, json};
type Result<T> = std::result::Result<T, String>;
const BAD: &str = "Не удалось прочитать подписи стратегий";
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Source {
    Stock,
    Generated,
    Mod,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Row {
    pub v2: bool,
    pub name: String,
    source: Source,
}
fn key(v2: bool) -> &'static str {
    if v2 {
        "strategyLabelsV2"
    } else {
        "strategyLabelsV1"
    }
}
fn clean(text: &str) -> bool {
    text.chars().count() <= 96
        && !text
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}
fn properties<'a>(
    c: &'a mut Value,
    v2: bool,
    group: &str,
) -> Result<&'a mut serde_json::Map<String, Value>> {
    if !c.is_object() || (!c[key(v2)].is_null() && !c[key(v2)].is_object()) {
        return Err(BAD.into());
    }
    let data = &mut c[key(v2)][group];
    if data.is_null() {
        *data = json!({});
    }
    data.as_object_mut().ok_or_else(|| BAD.to_owned())
}
fn replace_prop(
    c: &mut Value,
    v2: bool,
    group: &str,
    id: &str,
    value: Option<Value>,
) -> Result<()> {
    let obj = properties(c, v2, group)?;
    if let Some(value) = value {
        if obj.len() >= 1024 && !obj.contains_key(id) {
            return Err("Слишком много подписей в списке".into());
        }
        obj.insert(id.to_owned(), value);
    } else {
        obj.remove(id);
    }
    Ok(())
}
pub fn hidden(c: &Value, v2: bool, name: &str) -> bool {
    c[key(v2)]["hidden"][name] == true
}
pub fn hidden_count(c: &Value, v2: bool) -> usize {
    zapret::names(v2).filter(|n| hidden(c, v2, n)).count()
}
pub fn show_all(c: &mut Value, v2: bool) -> Result<()> {
    properties(c, v2, "hidden")?.clear();
    Ok(())
}
pub fn unhide(c: &mut Value, v2: bool, name: &str) -> Result<()> {
    if hidden(c, v2, name) {
        replace_prop(c, v2, "hidden", name, None)?
    }
    Ok(())
}
impl Row {
    pub fn stock(v2: bool, name: &str) -> Self {
        Self {
            v2,
            name: name.into(),
            source: Source::Stock,
        }
    }
    pub fn local(v2: bool, name: &str) -> Self {
        Self {
            v2,
            name: name.into(),
            source: Source::Mod,
        }
    }
    pub fn item(v2: bool, item: &share::Item) -> Self {
        Self::catalog(v2, &item.name, item.generated.is_some())
    }
    pub fn catalog(v2: bool, name: &str, generated: bool) -> Self {
        if generated {
            Self {
                v2,
                name: name.into(),
                source: Source::Generated,
            }
        } else {
            Self::stock(v2, name)
        }
    }
    pub fn choice(choice: &zapret::Choice) -> Self {
        if let Some(n) = &choice.custom {
            Self::local(choice.v2, n)
        } else {
            Self::catalog(choice.v2, &choice.name, choice.generated.is_some())
        }
    }
    pub fn is_mod(&self) -> bool {
        self.source == Source::Mod
    }
    pub fn removable(&self) -> bool {
        self.source == Source::Stock
    }
    fn bucket(&self) -> &'static str {
        match self.source {
            Source::Stock => "stock",
            Source::Generated => "generated",
            Source::Mod => "mods",
        }
    }
    // A mod with the same basename as an installed strategy cannot rename it.
    fn matches_record(&self, record: &Value) -> bool {
        !self.is_mod()
            && record["IsFromMod"] != true
            && (record["IsGenerated"] == true) == (self.source == Source::Generated)
            && record["Name"]
                .as_str()
                .is_some_and(|id| id.trim_end_matches(".bat").eq_ignore_ascii_case(&self.name))
    }
    pub fn alias<'a>(&self, c: &'a Value) -> Option<&'a str> {
        let given = c[key(self.v2)][self.bucket()][&self.name].as_str();
        given
            .or_else(|| {
                let record = results::find(c, self.v2, &self.name)?;
                if self.matches_record(record) {
                    record["CustomName"].as_str()
                } else {
                    None
                }
            })
            .map(str::trim)
            .filter(|s| !s.is_empty() && clean(s))
    }
    pub fn title(&self, c: &Value, default: String) -> String {
        self.alias(c).map(str::to_owned).unwrap_or(default)
    }
    pub fn rename(&self, c: &mut Value, text: &str) -> Result<()> {
        let text = text.trim();
        if !clean(text) {
            return Err("Укажите до 96 символов в одну строку".into());
        }
        let alias = (!text.is_empty() && text != self.name && text != format!("{}.bat", self.name))
            .then(|| json!(text));
        replace_prop(c, self.v2, self.bucket(), &self.name, alias.clone())?;
        // Mirror the optional WPF display name when the result actually exists.
        // Never invent a test record merely to save an alias.
        for group in ["ValidConfigs", "PartialConfigs"] {
            if let Some(list) = c
                .get_mut(cache(self.v2))
                .and_then(|v| v.get_mut(group))
                .and_then(Value::as_array_mut)
            {
                for record in list.iter_mut().filter(|v| self.matches_record(v)) {
                    record["CustomName"] = alias.clone().unwrap_or(Value::Null);
                }
            }
        }
        Ok(())
    }
    pub fn favorite(&self, c: &Value) -> bool {
        if self.is_mod() {
            c[key(self.v2)]["modStars"][&self.name] == true
        } else {
            favorite(c, self.v2, &self.name)
        }
    }
    pub fn star(&self, c: &mut Value) -> Result<()> {
        if self.is_mod() {
            let desired = (!self.favorite(c)).then_some(Value::Bool(true));
            return replace_prop(c, self.v2, "modStars", &self.name, desired);
        }
        if !c[cache(self.v2)].is_object() && !c[cache(self.v2)].is_null() {
            return Err(BAD.into());
        }
        let before = self.favorite(c);
        toggle(c, self.v2, &self.name);
        if self.favorite(c) == before {
            return Err("Список стратегий изменился".into());
        }
        Ok(())
    }
    pub fn hide(&self, c: &mut Value) -> Result<()> {
        if !self.removable() || !zapret::names(self.v2).any(|s| s == self.name) {
            return Err("Удалять можно только штатные стратегии из списка".into());
        }
        replace_prop(c, self.v2, "hidden", &self.name, Some(Value::Bool(true)))?;
        if self.favorite(c) {
            self.star(c)?
        }
        self.rename(c, "")?;
        results::forget(c, self.v2, &self.name);
        // Keep the controller and the saved choice intact until the owner
        // explicitly selects another row. This is a list action, not a launch.
        Ok(())
    }
}
/// When replacing an entire cache take the imported WPF display names for
/// matching rows. Keep aliases of unrelated rows and local mods.
pub fn incoming(c: &mut Value, v2: bool) -> Result<()> {
    let list = zapret::names(v2)
        .map(|name| Row::stock(v2, &name))
        .chain(if v2 {
            zapret::recipes::all(c)
                .into_iter()
                .map(|name| Row::catalog(true, &name, true))
                .collect()
        } else {
            Vec::new()
        });
    for row in list {
        if let Some(item) = results::find(c, v2, &row.name).filter(|v| row.matches_record(v)) {
            let alias = item["CustomName"]
                .as_str()
                .filter(|s| clean(s))
                .unwrap_or_default()
                .to_owned();
            row.rename(c, &alias)?;
            unhide(c, v2, &row.name)?;
        }
        if row.favorite(c) {
            unhide(c, v2, &row.name)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn measurement(good: u32) -> Value {
        json!({"Name":"general.bat","SuccessCount":good,"ErrorCount":2-good,"IsValid":good==2,"Tests":{}})
    }
    #[test]
    fn row_identity_includes_source_and_generation() {
        let mut c = json!({"strategyV2":"general","zapretGeneration":2});
        let v1 = Row::stock(false, "general");
        let v2 = Row::stock(true, "general");
        let m = Row::local(true, "general");
        let before = share::Item::from_settings(&c, "general").unwrap();
        v1.rename(&mut c, "Один").unwrap();
        v2.rename(&mut c, "Два").unwrap();
        m.rename(&mut c, "Мод").unwrap();
        m.star(&mut c).unwrap();
        assert!(m.favorite(&c));
        assert!(!v2.favorite(&c));
        v2.star(&mut c).unwrap();
        assert!(!v1.favorite(&c));
        assert_eq!(v1.alias(&c), Some("Один"));
        assert_eq!(v2.alias(&c), Some("Два"));
        assert_eq!(m.alias(&c), Some("Мод"));
        assert_eq!(share::Item::from_settings(&c, "general").unwrap(), before);
        assert!(m.hide(&mut c).is_err());
        assert!(m.rename(&mut c, "a\u{202e}b").is_err());
        assert!(m.rename(&mut c, "a\nb").is_err());
        assert!(m.rename(&mut c, &"a".repeat(97)).is_err());
    }
    #[test]
    fn stock_removal_is_a_list_operation_and_restore_is_explicit() {
        let mut c = json!({"zapretGeneration":2,"strategyV2":"general","customV2":"External Mod"});
        let row = Row::stock(true, "general");
        row.star(&mut c).unwrap();
        results::save(&mut c, true, &[measurement(1)]).unwrap();
        assert!(results::partial(&c, true, 0));
        row.hide(&mut c).unwrap();
        assert_eq!(c["strategyV2"], "general");
        assert_eq!(c["customV2"], "External Mod");
        assert!(!results::partial(&c, true, 0));
        assert!(!row.favorite(&c));
        assert!(results::find(&c, true, "general").is_none());
        assert!(zapret::names(true).any(|s| s == "general"));
        assert!(
            !results::visible(&c, true, 0, 0, 0)
                .iter()
                .any(|s| s == "general")
        );
        assert_eq!(hidden_count(&c, true), 1);
        assert_eq!(hidden_count(&c, false), 0);
        results::save(&mut c, true, &[measurement(2)]).unwrap();
        assert!(hidden(&c, true, "general"));
        show_all(&mut c, true).unwrap();
        assert!(
            results::visible(&c, true, 0, 0, 0)
                .iter()
                .any(|s| s == "general")
        );
    }
    #[test]
    fn names_survive_empty_results_and_are_synced_to_wpf_records() {
        let mut c = json!({});
        let row = Row::stock(true, "general");
        row.rename(&mut c, "Подпись").unwrap();
        assert!(results::find(&c, true, "general").is_none());
        results::save(&mut c, true, &[measurement(1)]).unwrap();
        let exported = super::super::export(&c, true).unwrap();
        assert_eq!(exported["PartialConfigs"][0]["CustomName"], "Подпись");
        results::save(&mut c, true, &[measurement(0)]).unwrap();
        assert!(results::find(&c, true, "general").is_none());
        assert_eq!(row.alias(&c), Some("Подпись"));
        row.rename(&mut c, "  ").unwrap();
        assert_eq!(row.alias(&c), None);
        row.rename(&mut c, "zzz").unwrap();
        assert_eq!(
            results::visible(&c, true, 0, 0, 2).last().unwrap(),
            "general"
        );
        let mut fresh = json!({"strategyV2":"keep","customV2":"example"});
        super::super::import(&mut fresh, true, &exported, false).unwrap();
        assert_eq!(row.alias(&fresh), Some("Подпись"));
        assert_eq!(fresh["strategyV2"], "keep");
        assert_eq!(fresh["customV2"], "example");
        super::super::import(&mut fresh, true, &exported, true).unwrap();
        assert_eq!(fresh["strategyV2"], "general");
        assert!(fresh["customV2"].is_null());
        row.rename(&mut fresh, "general.bat").unwrap();
        assert!(results::find(&fresh, true, "general").unwrap()["CustomName"].is_null());
    }
    #[test]
    fn generated_partial_is_not_a_stock_filter_and_cannot_be_removed() {
        let mut c = json!({"zapretGeneration":2});
        let v = zapret::recipes::queue(2).into_iter().next().unwrap();
        let id = v.render().unwrap().id();
        zapret::recipes::add(&mut c, &id, &v).unwrap();
        let before = share::Item::from_settings(&c, &id).unwrap();
        let row = Row::item(true, &before);
        row.star(&mut c).unwrap();
        row.rename(&mut c, "Favorite").unwrap();
        assert!(row.favorite(&c));
        assert!(row.hide(&mut c).is_err());
        let mut score = measurement(1);
        score["Name"] = json!(format!("{id}.bat"));
        score["IsGenerated"] = true.into();
        results::save(&mut c, true, &[score]).unwrap();
        assert!(!results::partial(&c, true, 0));
        assert!(results::visible(&c, true, 0, 2, 0).is_empty());
        assert_eq!(share::Item::from_settings(&c, &id).unwrap(), before);
        assert_eq!(row.alias(&c), Some("Favorite"));
    }
}
