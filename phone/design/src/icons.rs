//! Icons, drawn in the colour of the text around them.

use rune::Icon;

/// The same drawing as the icon on the phone's home screen.
pub static LOGO: Icon = Icon {
    name: "logo",
    view: 100.0,
    body: include_str!("../../../favicon.svg"),
};

pub static BACK: Icon = Icon {
    name: "back",
    view: 16.0,
    body: r#"<path d="M10 3L5 8L10 13" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static NEXT: Icon = Icon {
    name: "next",
    view: 16.0,
    body: r#"<path d="M6 3L11 8L6 13" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static DOWN: Icon = Icon {
    name: "down",
    view: 16.0,
    body: r#"<path d="M3 6L8 11L13 6" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static DOTS: Icon = Icon {
    name: "dots",
    view: 16.0,
    body: r#"<circle cx="3" cy="8" r="1.4" fill="currentColor"/><circle cx="8" cy="8" r="1.4" fill="currentColor"/><circle cx="13" cy="8" r="1.4" fill="currentColor"/>"#,
};

pub static NEW_PIN: Icon = Icon {
    name: "new-pin",
    view: 16.0,
    body: r#"<path d="M8 14.4C8 14.4 3 10.2 3 6.6A5 5 0 0 1 13 6.6C13 10.2 8 14.4 8 14.4ZM8 4.5V8.7M5.9 6.6H10.1" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static EXPAND: Icon = Icon {
    name: "expand",
    view: 16.0,
    body: r#"<path d="M9.5 2.8H13.2V6.5M13.2 2.8L9.2 6.8M6.5 13.2H2.8V9.5M2.8 13.2L6.8 9.2" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static PENCIL: Icon = Icon {
    name: "pencil",
    view: 16.0,
    body: r#"<path d="M3 13L3.7 10.2L10.8 3.1A1.5 1.5 0 0 1 12.9 5.2L5.8 12.3Z" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/>"#,
};

pub static PLUS: Icon = Icon {
    name: "plus",
    view: 16.0,
    body: r#"<path d="M8 3V13M3 8H13" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"/>"#,
};

pub static TICK: Icon = Icon {
    name: "tick",
    view: 16.0,
    body: r#"<path d="M3.2 8.6L6.6 12L13 4.6" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static MINUS: Icon = Icon {
    name: "minus",
    view: 16.0,
    body: r#"<path d="M3 8H13" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"/>"#,
};

pub static WARNING: Icon = Icon {
    name: "warning",
    view: 16.0,
    body: r#"<path d="M8 2.2L14.4 13.4H1.6Z" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/><path d="M8 6.4V9.4" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/><circle cx="8" cy="11.4" r="0.9" fill="currentColor"/>"#,
};

/// Round, so that it differs from a warning without its colour, too.
pub static ERROR: Icon = Icon {
    name: "error",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="6.4" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M8 4.7V8.4" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/><circle cx="8" cy="11" r="0.9" fill="currentColor"/>"#,
};

pub static SHOP: Icon = Icon {
    name: "shop",
    view: 16.0,
    body: r#"<path d="M3.2 5.6H12.8L13.4 13.6H2.6Z" fill="currentColor" stroke="currentColor" stroke-width="1" stroke-linejoin="round"/><path d="M5.5 5.4V4.6A2.5 2.5 0 0 1 10.5 4.6V5.4" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>"#,
};

pub static FOOD: Icon = Icon {
    name: "food",
    view: 16.0,
    body: r#"<path d="M5 7V13.8M3 2.2V5.2A2 2 0 0 0 7 5.2V2.2M5 2.2V6M11 13.8V2.4C9.3 3.4 8.8 6 9.1 9H11" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static HEALTH: Icon = Icon {
    name: "health",
    view: 16.0,
    body: r#"<path d="M8 3V13M3 8H13" fill="none" stroke="currentColor" stroke-width="3.2" stroke-linecap="round"/>"#,
};

pub static BEAUTY: Icon = Icon {
    name: "beauty",
    view: 16.0,
    body: r#"<circle cx="4" cy="4.2" r="1.8" fill="none" stroke="currentColor" stroke-width="1.5"/><circle cx="4" cy="11.8" r="1.8" fill="none" stroke="currentColor" stroke-width="1.5"/><path d="M5.5 5.3L13.4 11.6M5.5 10.7L13.4 4.4" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>"#,
};

pub static OFFICE: Icon = Icon {
    name: "office",
    view: 16.0,
    body: r#"<path d="M2.6 5.4H13.4V12.8H2.6Z" fill="currentColor" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round"/><path d="M5.8 5V3.4H10.2V5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"/>"#,
};

pub static OTHER: Icon = Icon {
    name: "other",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="3" fill="currentColor"/>"#,
};

/// All icons, for the gallery.
pub static ALL: [&Icon; 19] = [
    &LOGO, &BACK, &NEXT, &DOWN, &DOTS, &NEW_PIN, &EXPAND, &PENCIL, &PLUS, &TICK, &MINUS, &WARNING,
    &ERROR, &SHOP, &FOOD, &HEALTH, &BEAUTY, &OFFICE, &OTHER,
];
