//! Common kinds of businesses, for places that are not in OpenStreetMap yet.

/// The keys that say what a place is, most important first.
pub const KEYS: [&str; 7] = [
    "shop",
    "amenity",
    "office",
    "craft",
    "healthcare",
    "leisure",
    "tourism",
];

/// Things on the street that have the same keys as businesses.
const STREET: [&str; 52] = [
    "artwork",
    "atm",
    "bbq",
    "bench",
    "bicycle_parking",
    "bicycle_rental",
    "bicycle_repair_station",
    "car_sharing",
    "charging_station",
    "clock",
    "compressed_air",
    "device_charging_station",
    "dog_park",
    "drinking_water",
    "fitness_station",
    "fountain",
    "garden",
    "grit_bin",
    "hunting_stand",
    "information",
    "letter_box",
    "loading_dock",
    "lounger",
    "motorcycle_parking",
    "outdoor_seating",
    "park",
    "parking",
    "parking_entrance",
    "parking_space",
    "photo_booth",
    "picnic_table",
    "pitch",
    "playground",
    "post_box",
    "public_bookcase",
    "recycling",
    "schoolyard",
    "shelter",
    "smoking_area",
    "swimming_pool",
    "taxi",
    "telephone",
    "ticket_validator",
    "toilets",
    "track",
    "vending_machine",
    "viewpoint",
    "waste_basket",
    "waste_disposal",
    "water_point",
    "watering_place",
    "weighbridge",
];

/// What a place is, as the key and value of its most important tag. None if it is no business.
pub fn business(tags: &crate::data::Tags) -> Option<(&'static str, &str)> {
    KEYS.iter().find_map(|key| {
        let value = tags.get(*key)?;
        (!STREET.contains(&value.as_str())).then_some((*key, value.as_str()))
    })
}

/// Tags with a short explanation where the tag alone could be misunderstood.
pub const KINDS: &[(&str, &str)] = &[
    ("shop=alcohol", "alcohol to take away"),
    ("shop=art", "art gallery that sells"),
    ("shop=baby_goods", ""),
    ("shop=bakery", ""),
    ("shop=beauty", "beauty salon, cosmetic treatments"),
    ("shop=beauty beauty=nails", "nail studio"),
    ("shop=bed", "beds and mattresses"),
    ("shop=bicycle", ""),
    ("shop=books", ""),
    ("shop=boutique", "small, expensive fashion shop"),
    ("shop=butcher", "meat and sausages"),
    ("shop=car_parts", ""),
    ("shop=car_repair", ""),
    ("shop=carpet", ""),
    ("shop=charity", "second-hand goods for charity"),
    ("shop=cheese", ""),
    ("shop=chemist", "drugstore without prescriptions"),
    ("shop=chocolate", ""),
    ("shop=clothes", ""),
    ("shop=coffee", "coffee beans to take home"),
    ("shop=computer", ""),
    ("shop=confectionery", "sweets and cakes to take away"),
    ("shop=convenience", "small grocery shop"),
    ("shop=copyshop", "printing and copying"),
    ("shop=cosmetics", ""),
    ("shop=curtain", ""),
    ("shop=deli", "fine or traditional food"),
    ("shop=doityourself", "tools and building materials"),
    ("shop=dry_cleaning", ""),
    ("shop=e-cigarette", ""),
    ("shop=electronics", ""),
    ("shop=erotic", ""),
    ("shop=estate_agent", ""),
    ("shop=fabric", ""),
    ("shop=florist", "flowers"),
    ("shop=frame", "picture frames"),
    ("shop=funeral_directors", ""),
    ("shop=furniture", ""),
    ("shop=garden_centre", ""),
    ("shop=gift", ""),
    ("shop=greengrocer", "fruit and vegetables"),
    ("shop=hairdresser", "hair salon or barber"),
    ("shop=hardware", ""),
    ("shop=health_food", "organic or healthy food"),
    ("shop=hearing_aids", ""),
    ("shop=herbalist", ""),
    ("shop=houseware", ""),
    ("shop=interior_decoration", ""),
    ("shop=jewelry", ""),
    ("shop=kiosk", "newspapers, cigarettes and snacks"),
    ("shop=kitchen", "fitted kitchens"),
    ("shop=laundry", ""),
    ("shop=lighting", "lamps"),
    ("shop=locksmith", "keys"),
    ("shop=lottery", ""),
    ("shop=massage", "massage or spa"),
    ("shop=medical_supply", ""),
    ("shop=mobile_phone", ""),
    ("shop=money_lender", ""),
    ("shop=motorcycle", ""),
    ("shop=music", ""),
    ("shop=musical_instrument", ""),
    ("shop=optician", "glasses"),
    ("shop=outdoor", "hiking and camping"),
    ("shop=outpost", "pickup point of an online shop"),
    ("shop=paint", ""),
    ("shop=pastry", "cakes and pastries"),
    ("shop=pawnbroker", ""),
    ("shop=perfumery", ""),
    ("shop=pet", "pet food and supplies"),
    ("shop=pet_grooming", ""),
    ("shop=photo", "photographer or photo prints"),
    ("shop=seafood", "fish"),
    ("shop=second_hand", ""),
    ("shop=sewing", ""),
    ("shop=shoe_repair", ""),
    ("shop=shoes", ""),
    ("shop=solarium", ""),
    ("shop=sports", ""),
    ("shop=stationery", "paper and office supplies"),
    ("shop=supermarket", ""),
    ("shop=tailor", ""),
    ("shop=tattoo", ""),
    ("shop=tea", ""),
    ("shop=tiles", ""),
    ("shop=tobacco", ""),
    ("shop=toys", ""),
    ("shop=travel_agency", ""),
    ("shop=tyres", ""),
    ("shop=variety_store", "cheap goods of all kinds"),
    ("shop=watches", ""),
    ("shop=wine", ""),
    ("amenity=arts_centre", ""),
    ("amenity=bank", ""),
    ("amenity=bar", ""),
    ("amenity=bureau_de_change", "currency exchange"),
    ("amenity=cafe", "coffee, tea or bubble tea to drink there"),
    ("amenity=car_wash", ""),
    ("amenity=childcare", ""),
    ("amenity=cinema", ""),
    ("amenity=clinic", "several doctors or treatments"),
    (
        "amenity=community_centre",
        "local centre for events, courses and meetings",
    ),
    ("amenity=dancing_school", ""),
    ("amenity=dentist", ""),
    ("amenity=doctors", "practice of one or a few doctors"),
    ("amenity=driving_school", ""),
    (
        "amenity=fast_food",
        "counter service, also kebab or pizza to take away",
    ),
    ("amenity=ice_cream", ""),
    ("amenity=kindergarten", ""),
    ("amenity=language_school", ""),
    ("amenity=library", ""),
    ("amenity=music_school", ""),
    ("amenity=nightclub", ""),
    (
        "amenity=parcel_locker",
        "machine to pick up and send parcels, without staff",
    ),
    ("amenity=pharmacy", ""),
    ("amenity=place_of_worship", "church, mosque or temple"),
    ("amenity=post_office", ""),
    ("amenity=pub", ""),
    ("amenity=restaurant", "table service"),
    ("amenity=school", ""),
    ("amenity=theatre", ""),
    ("amenity=veterinary", ""),
    ("healthcare=laboratory", "blood tests"),
    (
        "healthcare=physiotherapist",
        "physiotherapy and rehabilitation",
    ),
    ("healthcare=psychotherapist", ""),
    ("office=accountant", ""),
    ("office=architect", ""),
    ("office=company", "any other company"),
    ("office=estate_agent", ""),
    ("office=government", ""),
    ("office=insurance", ""),
    ("office=lawyer", ""),
    ("office=notary", ""),
    ("office=travel_agent", ""),
    ("craft=electronics_repair", ""),
    ("craft=photographer", ""),
    ("craft=shoemaker", ""),
    ("leisure=dance", ""),
    ("leisure=fitness_centre", "gym or yoga"),
    ("leisure=sauna", ""),
    ("tourism=gallery", "art to look at"),
    ("tourism=guest_house", ""),
    ("tourism=hostel", ""),
    ("tourism=hotel", ""),
    ("tourism=museum", ""),
];

/// Whether these are tags like `shop=beauty beauty=nails`, of which the first says what a place is. It
/// does not have to be one of the common kinds.
pub fn is_kind(kind: &str) -> bool {
    let plain = |text: &str| {
        !text.is_empty()
            && text.len() <= 60
            && text
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_-;:".contains(c))
    };
    let mut seen = Vec::new();
    kind.split(' ').all(|tag| {
        tag.split_once('=').is_some_and(|(key, value)| {
            let is_new = !seen.contains(&key);
            seen.push(key);
            is_new && plain(key) && plain(value)
        })
    }) && tags(kind)
        .next()
        .is_some_and(|(key, _)| KEYS.contains(&key))
}

/// The tags of a kind, such as `shop=beauty beauty=nails`.
pub fn tags(kind: &str) -> impl Iterator<Item = (&str, &str)> {
    kind.split(' ').filter_map(|tag| tag.split_once('='))
}

/// A short name, such as "nails", "insurance office" or "car repair".
pub fn label(key: &str, value: &str) -> String {
    let words = value.replace(['_', ';'], " ");
    match key {
        _ if value == "yes" => key.to_owned(),
        "office" => format!("{words} office"),
        _ => words,
    }
}

/// The short name of a kind, such as `shop=beauty beauty=nails`.
pub fn kind_label(kind: &str) -> String {
    tags(kind)
        .last()
        .map_or_else(|| kind.to_owned(), |(key, value)| label(key, value))
}

/// What a place is, by its most important tag.
pub fn place_label(tags: &crate::data::Tags) -> Option<String> {
    KEYS.iter()
        .find_map(|key| Some(label(key, tags.get(*key)?)))
}

/// The most important tag that says what a place is, such as `shop=tea`.
pub fn place_tag(tags: &crate::data::Tags) -> Option<String> {
    KEYS.iter()
        .find_map(|key| Some(format!("{key}={}", tags.get(*key)?)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_have_short_names() {
        assert_eq!(kind_label("shop=beauty beauty=nails"), "nails");
        assert_eq!(kind_label("office=insurance"), "insurance office");
        assert_eq!(kind_label("shop=car_repair"), "car repair");
        let tags = [("shop", "yes"), ("name", "A")].map(|(k, v)| (k.to_owned(), v.to_owned()));
        assert_eq!(place_label(&tags.into()).as_deref(), Some("shop"));
        assert_eq!(
            place_tag(&[("shop".to_owned(), "yes".to_owned())].into()).as_deref(),
            Some("shop=yes")
        );
    }

    #[test]
    fn kinds_are_tags_that_say_what_a_place_is() {
        for good in [
            "shop=massage",
            "shop=beauty beauty=nails",
            "shop=e-cigarette",
        ] {
            assert!(is_kind(good), "{good}");
        }
        for bad in [
            "",
            "shop",
            "shop=",
            "name=Bakery",
            "shop=Bakery",
            "shop=a  b=c",
            "building=yes",
            "shop=tea shop=coffee",
        ] {
            assert!(!is_kind(bad), "{bad}");
        }
    }

    #[test]
    fn every_kind_is_a_tag_that_says_what_a_place_is() {
        let mut seen = std::collections::HashSet::new();
        for (kind, _) in KINDS {
            assert!(seen.insert(kind), "{kind} appears twice");
            let (key, value) = tags(kind).next().unwrap_or_default();
            assert!(KEYS.contains(&key) && !value.is_empty(), "{kind}");
        }
    }
}
