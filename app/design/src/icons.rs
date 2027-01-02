//! Icons, drawn in the colour of the text around them.

use rune::Icon;

/// The same drawing as the icon on the phone's home screen.
pub static LOGO: Icon = Icon {
    name: "logo",
    view: 100.0,
    body: include_str!("../../../favicon.svg"),
};

/// OpenAI's own drawing, from developers.openai.com/siwc/ui-ux-guidelines. Only for what ChatGPT does.
pub static CHATGPT: Icon = Icon {
    name: "chatgpt",
    view: 21.0,
    body: r#"<path d="M11.8102 19.1625C11.2327 19.1625 10.6841 19.0528 10.1643 18.8334C9.64459 18.6139 9.18259 18.3078 8.77834 17.9151C8.33944 18.0653 7.88322 18.1404 7.40967 18.1404C6.63582 18.1404 5.91972 17.9498 5.26137 17.5686C4.60302 17.1875 4.07172 16.6677 3.66747 16.0094C3.27477 15.351 3.07842 14.6176 3.07842 13.8091C3.07842 13.4742 3.12462 13.1103 3.21702 12.7176C2.75502 12.2903 2.39697 11.7994 2.14287 11.245C1.88877 10.679 1.76172 10.09 1.76172 9.47785C1.76172 8.85415 1.89454 8.25355 2.16019 7.67605C2.42584 7.09855 2.79544 6.6019 3.26899 6.1861C3.75409 5.75875 4.31427 5.46422 4.94952 5.30252C5.07657 4.64417 5.34222 4.05512 5.74647 3.53537C6.16227 3.00407 6.67047 2.58827 7.27107 2.28797C7.87167 1.98767 8.51269 1.83752 9.19414 1.83752C9.77164 1.83752 10.3203 1.94725 10.84 2.1667C11.3598 2.38615 11.8218 2.69222 12.226 3.08492C12.6649 2.93477 13.1211 2.8597 13.5947 2.8597C14.3685 2.8597 15.0846 3.05027 15.743 3.43142C16.4013 3.81257 16.9269 4.33232 17.3196 4.99067C17.7238 5.64902 17.9259 6.38245 17.9259 7.19095C17.9259 7.5259 17.8797 7.88973 17.7873 8.28242C18.2493 8.70977 18.6074 9.20643 18.8615 9.77238C19.1156 10.3268 19.2426 10.91 19.2426 11.5222C19.2426 12.1459 19.1098 12.7465 18.8442 13.324C18.5785 13.9015 18.2031 14.4039 17.718 14.8313C17.2445 15.2471 16.6901 15.5358 16.0548 15.6975C15.9278 16.3559 15.6564 16.9449 15.2406 17.4647C14.8363 17.996 14.3339 18.4118 13.7333 18.7121C13.1327 19.0124 12.4917 19.1625 11.8102 19.1625ZM7.53094 16.9969C8.10844 16.9969 8.61087 16.8756 9.03822 16.6331L12.2953 14.762C12.4108 14.6811 12.4686 14.5714 12.4686 14.4328V12.9429L8.27592 15.351C8.02182 15.5012 7.76772 15.5012 7.51362 15.351L4.23919 13.4626C4.23919 13.4973 4.23342 13.5377 4.22187 13.5839C4.22187 13.6301 4.22187 13.6994 4.22187 13.7918C4.22187 14.3808 4.36047 14.9237 4.63767 15.4203C4.92642 15.9054 5.32489 16.2866 5.83309 16.5638C6.34129 16.8525 6.90724 16.9969 7.53094 16.9969ZM7.70419 14.1729C7.77349 14.2076 7.83702 14.2249 7.89477 14.2249C7.95252 14.2249 8.01027 14.2076 8.06802 14.1729L9.36739 13.4279L5.19207 11.0024C4.93797 10.8523 4.81092 10.6271 4.81092 10.3268V6.56725C4.23342 6.82135 3.77142 7.21405 3.42492 7.74535C3.07842 8.2651 2.90517 8.8426 2.90517 9.47785C2.90517 10.0438 3.04954 10.5866 3.33829 11.1064C3.62704 11.6261 4.00242 12.0189 4.46442 12.2845L7.70419 14.1729ZM11.8102 18.0191C12.4224 18.0191 12.9768 17.8805 13.4734 17.6033C13.9701 17.3261 14.3628 16.9449 14.6515 16.4598C14.9403 15.9747 15.0846 15.4319 15.0846 14.8313V11.0891C15.0846 10.9505 15.0269 10.8465 14.9114 10.7772L13.5947 10.0149V14.8486C13.5947 15.1489 13.4676 15.3741 13.2135 15.5243L9.93912 17.4127C10.5051 17.817 11.1288 18.0191 11.8102 18.0191ZM12.4686 11.6781V9.32192L10.5108 8.21312L8.53579 9.32192V11.6781L10.5108 12.7869L12.4686 11.6781ZM7.40967 6.15145C7.40967 5.85115 7.53672 5.62592 7.79082 5.47577L11.0652 3.58735C10.4993 3.1831 9.87559 2.98097 9.19414 2.98097C8.58199 2.98097 8.02759 3.11957 7.53094 3.39677C7.03429 3.67397 6.64159 4.05512 6.35284 4.54022C6.07564 5.02532 5.93704 5.56817 5.93704 6.16878V9.89365C5.93704 10.0323 5.99479 10.142 6.11029 10.2228L7.40967 10.9851V6.15145ZM16.2108 14.4328C16.7883 14.1787 17.2445 13.786 17.5794 13.2547C17.9259 12.7234 18.0992 12.1459 18.0992 11.5222C18.0992 10.9562 17.9548 10.4134 17.6661 9.89365C17.3773 9.3739 17.0019 8.9812 16.5399 8.71555L13.3002 6.84445C13.2309 6.79825 13.1673 6.78092 13.1096 6.79248C13.0518 6.79248 12.9941 6.8098 12.9363 6.84445L11.637 7.5721L15.8296 10.0149C15.9567 10.0842 16.0491 10.1766 16.1068 10.2921C16.1761 10.3961 16.2108 10.5231 16.2108 10.6733V14.4328ZM12.7284 5.6317C12.9825 5.47 13.2366 5.47 13.4907 5.6317L16.7825 7.55477C16.7825 7.47393 16.7825 7.36997 16.7825 7.24292C16.7825 6.68852 16.6439 6.163 16.3667 5.66635C16.101 5.15815 15.7141 4.7539 15.2059 4.4536C14.7093 4.1533 14.1318 4.00315 13.4734 4.00315C12.8959 4.00315 12.3935 4.12442 11.9661 4.36697L8.70904 6.23808C8.59354 6.31892 8.53579 6.42865 8.53579 6.56725V8.0572L12.7284 5.6317Z" fill="currentColor"/>"#,
};

/// OpenStreetMap's own drawing, by Ken Vermette (CC BY-SA 3.0), and a trademark of the OpenStreetMap Foundation. Their
/// policy allows it only as it is, next to what leads to OpenStreetMap, on a page that also has their notice.
pub static OPENSTREETMAP: Icon = Icon {
    name: "openstreetmap",
    view: 256.0,
    body: include_str!("../logos/openstreetmap.svg"),
};

pub static GEAR: Icon = Icon {
    name: "gear",
    view: 24.0,
    body: r#"<path d="M8.37 5.60Q9.56 4.91 9.69 3.43L9.70 3.31Q9.84 1.83 11.64 1.83L12.36 1.83Q14.16 1.83 14.30 3.31L14.31 3.43Q14.44 4.91 15.63 5.60L15.73 5.65Q16.92 6.34 18.27 5.72L18.38 5.66Q19.73 5.04 20.63 6.60L20.99 7.23Q21.89 8.79 20.68 9.64L20.58 9.71Q19.36 10.57 19.36 11.94L19.36 12.06Q19.36 13.43 20.58 14.29L20.68 14.36Q21.89 15.21 20.99 16.77L20.63 17.40Q19.73 18.96 18.38 18.34L18.27 18.28Q16.92 17.66 15.73 18.35L15.63 18.40Q14.44 19.09 14.31 20.57L14.30 20.69Q14.16 22.17 12.36 22.17L11.64 22.17Q9.84 22.17 9.70 20.69L9.69 20.57Q9.56 19.09 8.37 18.40L8.27 18.35Q7.08 17.66 5.73 18.28L5.62 18.34Q4.27 18.96 3.37 17.40L3.01 16.77Q2.11 15.21 3.32 14.36L3.42 14.29Q4.64 13.43 4.64 12.06L4.64 11.94Q4.64 10.57 3.42 9.71L3.32 9.64Q2.11 8.79 3.01 7.23L3.37 6.60Q4.27 5.04 5.62 5.66L5.73 5.72Q7.08 6.34 8.27 5.65ZM8.8 12a3.2 3.2 0 1 0 6.4 0a3.2 3.2 0 1 0 -6.4 0Z" fill="currentColor" fill-rule="evenodd"/>"#,
};

pub static UP: Icon = Icon {
    name: "up",
    view: 16.0,
    body: r#"<path d="M8 13V3.5M4 7.2L8 3.2L12 7.2" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>"#,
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

/// The pin of the logo, which always has its colours.
pub static MAP_PIN: Icon = Icon {
    name: "map-pin",
    view: 40.0,
    body: r##"<g transform="translate(-30 -30)"><path d="M50 67.84L39.95 49.05A11.4 11.4 0 1 1 60.05 49.05Z" fill="#e9563b" stroke="#e9563b" stroke-width="1.82" stroke-linejoin="round"/><circle cx="50" cy="43.68" r="4.56" fill="#ffffff"/></g>"##,
};

pub static CAMERA: Icon = Icon {
    name: "camera",
    view: 24.0,
    body: r#"<path d="M4 7.5H7.5L9 5H15L16.5 7.5H20A1.5 1.5 0 0 1 21.5 9V17.5A1.5 1.5 0 0 1 20 19H4A1.5 1.5 0 0 1 2.5 17.5V9A1.5 1.5 0 0 1 4 7.5Z" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round"/><circle cx="12" cy="13" r="3.4" fill="none" stroke="currentColor" stroke-width="2"/>"#,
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

/// Shows where the mapper is.
pub static LOCATE: Icon = Icon {
    name: "locate",
    view: 24.0,
    body: r#"<circle cx="12" cy="12" r="6.5" fill="none" stroke="currentColor" stroke-width="2"/><circle cx="12" cy="12" r="2.4" fill="currentColor"/><path d="M12 2V5.5M12 18.5V22M2 12H5.5M18.5 12H22" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>"#,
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

pub static CLOSE: Icon = Icon {
    name: "close",
    view: 16.0,
    body: r#"<path d="M3.5 3.5L12.5 12.5M12.5 3.5L3.5 12.5" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/>"#,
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

/// It is its turn soon.
pub static CLOCK: Icon = Icon {
    name: "clock",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="6.4" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M8 4.6V8L10.3 9.6" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// In the place of a photo that is not there.
pub static NO_PICTURE: Icon = Icon {
    name: "no-picture",
    view: 24.0,
    body: r#"<path d="M7.5 4.5H18A1.8 1.8 0 0 1 19.8 6.3V16.8M17.4 19.5H6A1.8 1.8 0 0 1 4.2 17.7V6.6M4.2 16L8.6 11.6L16.2 19.2M13.4 13.2L14.8 11.8L19.8 16.8M3.4 3.4L20.6 20.6" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// All icons, for the gallery.
pub static ALL: [&Icon; 27] = [
    &LOGO,
    &CHATGPT,
    &UP,
    &BACK,
    &NEXT,
    &DOWN,
    &DOTS,
    &MAP_PIN,
    &CAMERA,
    &NEW_PIN,
    &EXPAND,
    &PENCIL,
    &PLUS,
    &TICK,
    &CLOSE,
    &MINUS,
    &WARNING,
    &ERROR,
    &SHOP,
    &FOOD,
    &HEALTH,
    &BEAUTY,
    &OFFICE,
    &OTHER,
    &NO_PICTURE,
    &CLOCK,
    &GEAR,
];
