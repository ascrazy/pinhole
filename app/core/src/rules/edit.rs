//! Suggests changes to a place from the facts on a photo.
//!
//! The same input always gives the same result, so an edit can be built again at any time.

use std::collections::BTreeMap;

use crate::data::{Action, Decision, Fact, Owner, PlaceAnswer, kinds};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use super::{
    hours::{self, Comparison},
    text::{self, Likeness},
};

/// Change the number when the same input gives another result.
pub const VERSION: i64 = 3;

pub type Tags = BTreeMap<String, String>;

pub struct Input<'a> {
    pub answer: PlaceAnswer,
    /// A map edit has no sign to compare with the current details.
    pub from_map: bool,
    /// The place's current tags. Empty for a new place.
    pub tags: &'a Tags,
    pub facts: &'a [Fact],
    /// What the sign says it is, such as `shop=massage`.
    pub kind: Option<&'a str>,
    /// The day the photo was taken.
    pub day: Option<NaiveDate>,
    pub by_hand: &'a ByHand,
}

/// What the mapper entered themselves, for example because no AI has read the photo. All of it wins over
/// what a sign says.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ByHand {
    /// By key.
    pub values: Tags,
    /// Whether `kind` is what the mapper chose. Then it is no guess that depends on the name.
    #[serde(default)]
    pub kind: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Fact,
    PlaceAnswer,
    CheckDate,
    /// The mapper wrote it, and nothing suggested it.
    User,
}

impl Source {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fact => "fact",
            Self::PlaceAnswer => "place_answer",
            Self::CheckDate => "check_date",
            Self::User => "user",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewChange {
    pub key: String,
    pub action: Action,
    pub source: Source,
    pub fact_id: Option<String>,
    /// An extra. The app leaves it out unless the mapper adds it.
    pub optional: bool,
    pub old: Option<String>,
    pub new: Option<String>,
    pub decision: Decision,
    /// Why the mapper should look twice.
    pub issues: Vec<&'static str>,
}

struct Builder<'a> {
    input: Input<'a>,
    changes: Vec<NewChange>,
    /// Whether the sign has another name than the map. Then the map's details may belong to a
    /// business that has left.
    other_name: bool,
    other_kind: bool,
    /// Keys for which the sign and the map agree.
    confirmed: Vec<&'static str>,
}

pub fn changes(input: Input) -> Vec<NewChange> {
    let mut builder = Builder {
        input,
        changes: Vec::new(),
        other_name: false,
        other_kind: false,
        confirmed: Vec::new(),
    };
    builder.name();
    builder.kind();
    let hours_seen = builder.hours();
    builder.phone();
    builder.website();
    builder.email();
    builder.extras();
    builder.by_hand();
    if !builder.input.from_map {
        builder.question_old_details();
    }
    builder.check_dates(hours_seen);
    builder.changes
}

/// Details that belong to a business and not to its rooms. A key such as `payment:cash` belongs to
/// its first part. Unknown keys stay, and so do address, floor and wheelchair access.
pub(super) fn is_detail(key: &str) -> bool {
    const DETAILS: [&str; 45] = [
        "alt_name",
        "beauty",
        "brand",
        "bulk_purchase",
        "check_date",
        "clothes",
        "contact",
        "cuisine",
        "delivery",
        "description",
        "diet",
        "dog",
        "drink",
        "email",
        "facebook",
        "fair_trade",
        "fax",
        "healthcare",
        "image",
        "instagram",
        "internet_access",
        "massage",
        "mobile",
        "name",
        "official_name",
        "old_name",
        "opening_hours",
        "operator",
        "organic",
        "origin",
        "payment",
        "phone",
        "reservation",
        "second_hand",
        "self_service",
        "service",
        "short_name",
        "smoking",
        "speciality",
        "start_date",
        "takeaway",
        "url",
        "website",
        "wikidata",
        "wikipedia",
    ];
    DETAILS.contains(&key.split(':').next().unwrap_or(key))
}

impl Builder<'_> {
    fn current(&self, key: &str) -> Option<&str> {
        self.input.tags.get(key).map(String::as_str)
    }

    /// The best fact of a kind: one that the model was sure of, if there is any.
    fn fact(&self, kind: &str) -> Option<&Fact> {
        let of_kind =
            |fact: &&Fact| fact.kind == kind && fact.owner == Owner::Business && !fact.temporary;
        let mut facts = self.input.facts.iter().filter(of_kind);
        let first = facts.clone().next();
        facts.find(|fact| fact.certain).or(first)
    }

    fn text(&self, kind: &str) -> Option<(String, String, bool)> {
        let fact = self.fact(kind)?;
        Some((fact.id.clone(), fact.text.clone()?, fact.certain))
    }

    fn put(&mut self, change: NewChange) {
        // A new value for a key replaces the removal of its old one.
        self.changes.retain(|known| known.key != change.key);
        if change.action == Action::Set && change.new == change.old {
            return;
        }
        self.changes.push(change);
    }

    /// Suggests a value from a fact. The mapper decides about each.
    fn suggest(
        &mut self,
        key: &str,
        value: String,
        fact: (String, bool),
        issues: Vec<&'static str>,
    ) {
        let (fact_id, certain) = fact;
        let mut issues = issues;
        if !certain {
            issues.push("unsure");
        }
        self.put(NewChange {
            key: key.into(),
            action: Action::Set,
            source: Source::Fact,
            fact_id: Some(fact_id),
            optional: false,
            old: self.input.tags.get(key).cloned(),
            new: Some(value),
            decision: Decision::Pending,
            issues,
        });
    }

    fn set(&mut self, key: &str, value: &str, source: Source, issues: Vec<&'static str>) {
        self.put(NewChange {
            key: key.into(),
            action: Action::Set,
            source,
            fact_id: None,
            optional: false,
            old: self.input.tags.get(key).cloned(),
            new: Some(value.into()),
            // Only the date is no question.
            decision: match source {
                Source::CheckDate | Source::User => Decision::Accepted,
                Source::Fact | Source::PlaceAnswer => Decision::Pending,
            },
            issues,
        });
    }

    fn remove(&mut self, key: &str) {
        let Some(old) = self.input.tags.get(key).cloned() else {
            return;
        };
        self.put(NewChange {
            key: key.into(),
            action: Action::Remove,
            source: Source::PlaceAnswer,
            fact_id: None,
            optional: false,
            old: Some(old),
            new: None,
            decision: Decision::Pending,
            issues: Vec::new(),
        });
    }

    /// If the sign has another name, asks about every detail that it does not show. A phone number
    /// may belong to the business that was there before. If the kind of business stays, so do
    /// details about it.
    fn question_old_details(&mut self) {
        const ABOUT_KIND: [&str; 7] = [
            "beauty",
            "clothes",
            "cuisine",
            "massage",
            "second_hand",
            "service",
            "speciality",
        ];
        if !self.other_name {
            return;
        }
        let first = |key: &str| key.split(':').next().unwrap_or_default().to_owned();
        let asks = |key: &&String| {
            is_detail(key)
                && *key != "check_date"
                && !kinds::KEYS.contains(&key.as_str())
                && (self.other_kind || !ABOUT_KIND.contains(&first(key).as_str()))
                && !self.confirmed.contains(&key.as_str())
                && !self.changes.iter().any(|change| change.key == **key)
        };
        let mut keys: Vec<_> = self.input.tags.keys().filter(asks).cloned().collect();
        // The date of the hours goes with them.
        if !keys.iter().any(|key| key == "opening_hours") {
            keys.retain(|key| key != "check_date:opening_hours");
        }
        for key in keys {
            self.remove(&key);
        }
    }

    /// Whether the place is also known by this name.
    fn is_known_as(&self, name: &str) -> bool {
        ["alt_name", "short_name", "official_name", "brand"]
            .iter()
            .filter_map(|key| self.current(key))
            .any(|known| text::likeness(name, known) != Likeness::Different)
    }

    fn name(&mut self) {
        if let Some(name) = self.input.by_hand.values.get("name") {
            let old = self.current("name");
            let is_other = old.is_some_and(|old| text::likeness(name, old) == Likeness::Different);
            self.other_name = is_other && !self.is_known_as(name);
            return;
        }
        let Some((id, sign, certain)) = self.text("name") else {
            return;
        };
        let (name, toned_down) = text::without_capitals(&sign);
        let mut issues = Vec::new();
        if toned_down {
            issues.push("from_capitals");
        }
        match self.current("name").map(|old| text::likeness(&sign, old)) {
            Some(Likeness::Same | Likeness::Part) => return,
            Some(Likeness::Spelling) => issues.push("spelling"),
            Some(Likeness::Different) if self.is_known_as(&sign) => return,
            Some(Likeness::Different) => self.other_name = true,
            None => {}
        }
        self.suggest("name", name, (id, certain), issues);
    }

    /// What the business is: for a new place, and for one that also has another name.
    fn kind(&mut self) {
        let Some(kind) = self.input.kind else { return };
        let tags: Vec<_> = kinds::tags(kind).collect();
        if self.input.answer == PlaceAnswer::Same {
            let wanted = tags.first().map(|(key, value)| kinds::label(key, value));
            let may_differ = self.other_name || self.input.by_hand.kind;
            if !may_differ || kinds::place_label(self.input.tags) == wanted {
                return;
            }
            self.other_kind = true;
        }
        for key in kinds::KEYS {
            if !tags.iter().any(|(known, _)| *known == key) {
                self.remove(key);
            }
        }
        // Without a sign that was read, the mapper chose it.
        let issues = if self.input.facts.is_empty() {
            Vec::new()
        } else {
            vec!["kind_guess"]
        };
        for (key, value) in tags {
            self.set(key, value, Source::PlaceAnswer, issues.clone());
        }
    }

    /// Puts what the mapper wrote in the place of every suggestion for the same detail.
    fn by_hand(&mut self) {
        for (key, value) in &self.input.by_hand.values {
            // It still belongs to what the sign says about it.
            let suggested = self.changes.iter().find(|change| change.key == *key);
            let of_kind = |kind| self.fact(kind).map(|fact| fact.id.clone());
            let fact_id = match key.as_str() {
                "name" => of_kind("name"),
                "opening_hours" => of_kind("hours"),
                _ => suggested.and_then(|change| change.fact_id.clone()),
            };
            self.set(key, value, Source::User, Vec::new());
            let written = self.changes.last_mut();
            if let Some(change) = written.filter(|change| change.key == *key) {
                change.fact_id = fact_id;
            }
        }
    }

    /// Returns whether the sign shows hours that can be compared.
    fn hours(&mut self) -> bool {
        if self.input.by_hand.values.contains_key("opening_hours") {
            return true;
        }
        let Some(fact) = self.fact("hours") else {
            return false;
        };
        let (id, certain) = (fact.id.clone(), fact.certain);
        let mut issues = Vec::new();
        if fact.days_guessed {
            issues.push("days_guessed");
        }
        match hours::compare_fact(fact, self.current("opening_hours")) {
            None => return false,
            Some(Comparison::Same) => self.confirmed.push("opening_hours"),
            Some(Comparison::Different(value)) => {
                self.suggest("opening_hours", value, (id, certain), issues);
            }
            Some(Comparison::Unclear(value)) => {
                issues.push("unusual_notation");
                self.suggest("opening_hours", value, (id, certain), issues);
            }
        }
        true
    }

    /// Remembers the keys whose value fits the sign, and returns whether there are any.
    fn confirm(&mut self, keys: &[&'static str], fits: impl Fn(&str) -> bool) -> bool {
        let fitting = keys
            .iter()
            .filter(|key| self.current(key).is_some_and(&fits));
        let fitting: Vec<_> = fitting.copied().collect();
        self.confirmed.extend(&fitting);
        !fitting.is_empty()
    }

    /// The key a place already uses for this, or the usual one.
    fn key<'k>(&self, usual: &'k str, others: &[&'k str]) -> &'k str {
        if self.current(usual).is_some() {
            return usual;
        }
        others
            .iter()
            .find(|key| self.current(key).is_some())
            .copied()
            .unwrap_or(usual)
    }

    fn phone(&mut self) {
        let Some((id, sign, certain)) = self.text("phone") else {
            return;
        };
        let Some(number) = text::phone(&sign) else {
            return;
        };
        let keys = ["phone", "contact:phone", "mobile", "contact:mobile"];
        if self.confirm(&keys, |tag| text::has_phone(tag, &number)) {
            return;
        }
        let key = self.key("phone", &keys[1..2]);
        let issues = if self.current(key).is_some() {
            vec!["replaces"]
        } else {
            Vec::new()
        };
        self.suggest(key, number, (id, certain), issues);
    }

    fn website(&mut self) {
        let Some((id, sign, certain)) = self.text("website") else {
            return;
        };
        let Some(address) = text::website(&sign) else {
            return;
        };
        let keys = ["website", "contact:website", "url"];
        if self.confirm(&keys, |tag| text::same_website(tag, &address)) {
            return;
        }
        let key = self.key("website", &keys[1..]);
        let issues = if self.current(key).is_some() {
            vec!["replaces"]
        } else {
            Vec::new()
        };
        self.suggest(key, address, (id, certain), issues);
    }

    fn email(&mut self) {
        let Some((id, sign, certain)) = self.text("email") else {
            return;
        };
        let address = sign.trim().to_lowercase();
        let usable = address.split_once('@').is_some_and(|(name, host)| {
            !name.is_empty()
                && text::website(host).is_some()
                && !address.contains(char::is_whitespace)
        });
        let keys = ["email", "contact:email"];
        if !usable || self.confirm(&keys, |tag| tag.trim().to_lowercase() == address) {
            return;
        }
        let key = self.key("email", &keys[1..]);
        if self.current(key).is_none() || self.other_name {
            self.suggest(key, address, (id, certain), Vec::new());
        }
    }

    fn extra(&mut self, key: &str, value: &str, fact_id: String) {
        self.put(NewChange {
            key: key.into(),
            action: Action::Set,
            source: Source::Fact,
            fact_id: Some(fact_id),
            optional: true,
            old: self.input.tags.get(key).cloned(),
            new: Some(value.into()),
            decision: Decision::Rejected,
            issues: Vec::new(),
        });
    }

    fn extras(&mut self) {
        const CARDS: [(&str, &str); 6] = [
            ("visa", "payment:visa"),
            ("mastercard", "payment:mastercard"),
            ("american express", "payment:american_express"),
            ("amex", "payment:american_express"),
            ("blik", "payment:blik"),
            ("cash", "payment:cash"),
        ];
        for fact in self.input.facts {
            if fact.owner != Owner::Business || fact.temporary {
                continue;
            }
            let words = fact.text.as_deref().unwrap_or_default().to_lowercase();
            let not = words
                .split(|c: char| !c.is_alphanumeric())
                .any(|word| matches!(word, "no" | "not" | "without"));
            let tags: Vec<(&'static str, &str)> = match fact.kind.as_str() {
                "wifi" => vec![("internet_access", if not { "no" } else { "wlan" })],
                "dogs" => vec![("dog", if not { "no" } else { "yes" })],
                "appointment" => vec![("reservation", if not { "no" } else { "required" })],
                "payment" if !not => {
                    let named = CARDS.iter().filter(|(name, _)| words.contains(name));
                    named.map(|(_, key)| (*key, "yes")).collect()
                }
                _ => Vec::new(),
            };
            for (key, value) in tags {
                match self.current(key) {
                    None => self.extra(key, value, fact.id.clone()),
                    Some(known) if known == value => self.confirmed.push(key),
                    // What the map says may be about a business that has left.
                    Some(_) if self.other_name => {
                        let fact = (fact.id.clone(), fact.certain);
                        self.suggest(key, value.into(), fact, Vec::new());
                    }
                    Some(_) => {}
                }
            }
        }
    }

    fn check_dates(&mut self, hours_seen: bool) {
        self.check_date("check_date");
        if hours_seen {
            self.check_date("check_date:opening_hours");
        }
    }

    /// The day of the photo, unless someone checked later.
    fn check_date(&mut self, key: &str) {
        if self.input.by_hand.values.contains_key(key) {
            return;
        }
        let Some(day) = self.input.day.map(|day| day.format("%Y-%m-%d").to_string()) else {
            return;
        };
        // Dates in this form can be compared as text.
        if self.current(key).is_none_or(|known| known < day.as_str()) {
            self.set(key, &day, Source::CheckDate, Vec::new());
        }
    }
}

/// Whether an edit only confirms what the map already says.
pub fn only_confirms(sources: impl IntoIterator<Item = (Source, bool)>) -> bool {
    sources
        .into_iter()
        .all(|(source, optional)| optional || source == Source::CheckDate)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use crate::data::{Day, HoursRule, Interval};

    use super::*;

    fn fact(kind: &str, text: &str) -> Fact {
        Fact {
            id: format!("f-{kind}"),
            photo_id: "p".into(),
            kind: kind.into(),
            text: Some(text.into()),
            hours: None,
            days_guessed: false,
            quote: None,
            owner: Owner::Business,
            certain: true,
            temporary: false,
            area: None,
        }
    }

    fn weekdays(open: &str, close: &str) -> Fact {
        let rule = HoursRule {
            days: vec![Day::Mo, Day::Tu, Day::We, Day::Th, Day::Fr],
            closed: false,
            intervals: vec![Interval {
                open: open.into(),
                close: close.into(),
            }],
        };
        Fact {
            text: None,
            hours: Some(vec![rule]),
            ..fact("hours", "")
        }
    }

    fn tags(all: &[(&str, &str)]) -> Tags {
        all.iter()
            .map(|(k, v)| ((*k).into(), (*v).into()))
            .collect()
    }

    fn build(
        answer: PlaceAnswer,
        tags: &Tags,
        facts: &[Fact],
        kind: Option<&str>,
    ) -> Vec<NewChange> {
        let day = NaiveDate::from_ymd_opt(2026, 12, 24);
        changes(Input {
            answer,
            from_map: false,
            tags,
            facts,
            kind,
            day,
            by_hand: &ByHand::default(),
        })
    }

    /// Key, new value and decision, sorted by key.
    fn short(changes: &[NewChange]) -> Vec<(&str, Option<&str>, Decision)> {
        let mut all: Vec<_> = changes
            .iter()
            .map(|c| (c.key.as_str(), c.new.as_deref(), c.decision))
            .collect();
        all.sort_by_key(|(key, ..)| *key);
        all
    }

    use Decision::{Accepted, Pending, Rejected};

    #[test]
    fn a_place_that_is_still_correct_only_gets_a_date() {
        let tags = tags(&[
            ("name", "Papiernik by Empik"),
            ("shop", "stationery"),
            ("opening_hours", "Mo-Fr 10:00-20:00"),
            ("phone", "+48 22 211 34 88"),
            ("website", "https://empik.com/"),
            ("check_date", "2024-09-09"),
        ]);
        let facts = [
            fact("name", "EMPIK"),
            weekdays("10:00", "20:00"),
            fact("phone", "22 211 34 88"),
            fact("website", "www.empik.com"),
        ];
        let changes = build(PlaceAnswer::Same, &tags, &facts, None);
        assert_eq!(
            short(&changes),
            [
                ("check_date", Some("2026-12-24"), Accepted),
                ("check_date:opening_hours", Some("2026-12-24"), Accepted),
            ]
        );
        assert!(only_confirms(
            changes.iter().map(|c| (c.source, c.optional))
        ));
    }

    #[test]
    fn a_later_check_is_not_replaced() {
        let tags = tags(&[("name", "A"), ("check_date", "2026-12-25")]);
        assert_eq!(build(PlaceAnswer::Same, &tags, &[], None), []);
    }

    #[test]
    fn every_change_waits_for_the_mapper() {
        let tags = tags(&[
            ("name", "Bubella"),
            ("opening_hours", "Mo-Fr 09:00-17:00"),
            ("phone", "+48 22 111 11 11"),
        ]);
        let unsure = Fact {
            certain: false,
            ..fact("website", "bubbella.pl")
        };
        let facts = [
            fact("name", "BUBBELLA"),
            weekdays("10:00", "20:00"),
            fact("phone", "799 111 997"),
            unsure,
        ];
        let changes = build(PlaceAnswer::Same, &tags, &facts, None);
        assert_eq!(
            short(&changes),
            [
                ("check_date", Some("2026-12-24"), Accepted),
                ("check_date:opening_hours", Some("2026-12-24"), Accepted),
                ("name", Some("Bubbella"), Pending),
                ("opening_hours", Some("Mo-Fr 10:00-20:00"), Pending),
                ("phone", Some("+48 799 111 997"), Pending),
                ("website", Some("https://bubbella.pl"), Pending),
            ]
        );
        let issues = |key: &str| &changes.iter().find(|c| c.key == key).unwrap().issues;
        assert_eq!(issues("name"), &["from_capitals", "spelling"]);
        assert_eq!(
            (issues("phone"), issues("website")),
            (&vec!["replaces"], &vec!["unsure"])
        );
        assert!(!only_confirms(
            changes.iter().map(|c| (c.source, c.optional))
        ));
    }

    #[test]
    fn foreign_and_dated_text_changes_nothing() {
        let foreign = Fact {
            owner: Owner::SomeoneElse,
            ..fact("phone", "509 197 000")
        };
        let unclear = Fact {
            owner: Owner::Unsure,
            ..fact("website", "example.org")
        };
        let holiday = Fact {
            temporary: true,
            ..weekdays("08:00", "12:00")
        };
        let changes = build(
            PlaceAnswer::Same,
            &tags(&[("name", "Żabka")]),
            &[foreign, unclear, holiday],
            None,
        );
        assert_eq!(
            short(&changes),
            [("check_date", Some("2026-12-24"), Accepted)]
        );
    }

    #[test]
    fn another_name_questions_what_the_sign_does_not_show() {
        let tags = tags(&[
            ("name", "Boucherie de Varsovie"),
            ("shop", "butcher"),
            ("phone", "+48 224 903 960"),
            ("website", "https://boucherie.pl"),
            ("opening_hours", "Mo-Fr 10:30-19:30"),
            ("service", "meat"),
            ("addr:street", "Przasnyska"),
        ]);
        let facts = [
            fact("name", "Buczeria Warszawska"),
            weekdays("10:30", "19:30"),
        ];
        let same_kind = build(PlaceAnswer::Same, &tags, &facts, Some("shop=butcher"));
        assert_eq!(
            short(&same_kind),
            [
                ("check_date", Some("2026-12-24"), Accepted),
                ("check_date:opening_hours", Some("2026-12-24"), Accepted),
                ("name", Some("Buczeria Warszawska"), Pending),
                ("phone", None, Pending),
                ("website", None, Pending),
            ]
        );
        // Without hours on the sign, the old ones are a question too.
        let nothing_else = build(PlaceAnswer::Same, &tags, &facts[..1], None);
        assert!(short(&nothing_else).contains(&("opening_hours", None, Pending)));
    }

    #[test]
    fn another_kind_of_business_replaces_every_detail() {
        let tags = tags(&[
            ("name", "Modus Tao"),
            ("shop", "massage"),
            ("massage", "thai"),
            ("phone", "+48 224 903 960"),
            ("contact:instagram", "tao"),
            ("internet_access", "wlan"),
            ("payment:cash", "yes"),
            ("opening_hours", "Mo-Fr 09:00-17:00"),
            ("addr:street", "Przasnyska"),
            ("wheelchair", "yes"),
            ("level", "0"),
        ]);
        let facts = [
            fact("name", "Thaim"),
            weekdays("09:00", "17:00"),
            fact("website", "thaim.pl"),
        ];
        let changes = build(PlaceAnswer::Same, &tags, &facts, Some("amenity=cafe"));
        assert_eq!(
            short(&changes),
            [
                ("amenity", Some("cafe"), Pending),
                ("check_date", Some("2026-12-24"), Accepted),
                ("check_date:opening_hours", Some("2026-12-24"), Accepted),
                ("contact:instagram", None, Pending),
                ("internet_access", None, Pending),
                ("massage", None, Pending),
                ("name", Some("Thaim"), Pending),
                ("payment:cash", None, Pending),
                ("phone", None, Pending),
                ("shop", None, Pending),
                ("website", Some("https://thaim.pl"), Pending),
            ]
        );
        // The hours happen to be the same, so nothing would be sent for them.
        assert!(changes.iter().all(|c| c.new != c.old));
    }

    #[test]
    fn a_name_that_the_map_also_knows_changes_nothing() {
        let tags = tags(&[
            ("name", "Sklep u Ani"),
            ("brand", "Żabka"),
            ("shop", "convenience"),
            ("phone", "+48 1"),
        ]);
        let changes = build(
            PlaceAnswer::Same,
            &tags,
            &[fact("name", "ŻABKA")],
            Some("shop=bakery"),
        );
        assert_eq!(
            short(&changes),
            [("check_date", Some("2026-12-24"), Accepted)]
        );
    }

    #[test]
    fn extras_under_another_name_are_compared() {
        let tags = tags(&[("name", "A"), ("internet_access", "no"), ("dog", "yes")]);
        let facts = [
            fact("name", "B"),
            fact("wifi", "available"),
            fact("dogs", "yes"),
        ];
        let changes = build(PlaceAnswer::Same, &tags, &facts, None);
        let of = |key: &str| changes.iter().find(|c| c.key == key);
        let wifi = of("internet_access").unwrap();
        assert_eq!((wifi.new.as_deref(), wifi.optional), (Some("wlan"), false));
        assert!(of("dog").is_none(), "the sign says the same");
    }

    #[test]
    fn a_new_place_gets_everything_the_sign_says() {
        let facts = [
            fact("name", "RAZOR ARTIST"),
            weekdays("09:00", "22:00"),
            fact("phone", "736 811 808"),
            fact("email", "Hi@Razor.pl"),
        ];
        let changes = build(
            PlaceAnswer::New,
            &Tags::new(),
            &facts,
            Some("shop=beauty beauty=nails"),
        );
        assert_eq!(
            short(&changes),
            [
                ("beauty", Some("nails"), Pending),
                ("check_date", Some("2026-12-24"), Accepted),
                ("check_date:opening_hours", Some("2026-12-24"), Accepted),
                ("email", Some("hi@razor.pl"), Pending),
                ("name", Some("Razor Artist"), Pending),
                ("opening_hours", Some("Mo-Fr 09:00-22:00"), Pending),
                ("phone", Some("+48 736 811 808"), Pending),
                ("shop", Some("beauty"), Pending),
            ]
        );
    }

    #[test]
    fn extras_are_left_out_until_the_mapper_adds_them() {
        let facts = [
            fact("wifi", "available"),
            fact("dogs", "no dogs"),
            fact("payment", "VISA, BLIK"),
            fact("appointment", "no appointment needed"),
            fact("parcels", "DHL"),
        ];
        let changes = build(
            PlaceAnswer::Same,
            &tags(&[("name", "A"), ("payment:visa", "yes")]),
            &facts,
            None,
        );
        assert_eq!(
            short(&changes),
            [
                ("check_date", Some("2026-12-24"), Accepted),
                ("dog", Some("no"), Rejected),
                ("internet_access", Some("wlan"), Rejected),
                ("payment:blik", Some("yes"), Rejected),
                ("reservation", Some("no"), Rejected),
            ]
        );
        assert!(only_confirms(
            changes.iter().map(|c| (c.source, c.optional))
        ));
    }

    #[test]
    fn guessed_days_need_a_look() {
        let guess = Fact {
            text: Some("7:30 - 18:00".into()),
            days_guessed: true,
            ..weekdays("07:30", "18:00")
        };
        let changes = build(PlaceAnswer::Same, &tags(&[("name", "A")]), &[guess], None);
        let hours = changes.iter().find(|c| c.key == "opening_hours").unwrap();
        assert_eq!(
            (hours.new.as_deref(), hours.decision, &hours.issues[..]),
            (Some("Mo-Fr 07:30-18:00"), Pending, &["days_guessed"][..])
        );
    }

    #[test]
    fn unusual_hours_need_a_look() {
        let tags = tags(&[
            ("name", "A"),
            ("opening_hours", "Mo-Fr 09:00-17:00 \"by appointment\""),
        ]);
        let changes = build(
            PlaceAnswer::Same,
            &tags,
            &[weekdays("09:00", "17:00")],
            None,
        );
        let hours = changes.iter().find(|c| c.key == "opening_hours").unwrap();
        assert_eq!(
            (hours.decision, &hours.issues[..]),
            (Pending, &["unusual_notation"][..])
        );
    }
}
