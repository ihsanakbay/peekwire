//! The icons Rune's own set does not have.

use rune::Icon;

/// What a request came from: this Mac, or a simulator.
pub fn device(is_mac: bool) -> &'static Icon {
    if is_mac { &LAPTOP } else { &PHONE }
}

pub static SIDEBAR: Icon = Icon {
    name: "peekwire-sidebar",
    view: 16.,
    body: r#"<rect x="2" y="3" width="12" height="10" rx="2" stroke="currentColor"/><path d="M6.5 3V13" stroke="currentColor"/>"#,
};
pub static SETTINGS: Icon = Icon {
    name: "peekwire-settings",
    view: 16.,
    body: r#"<path d="M6.90 3.43L7.03 1.88L8.97 1.88L9.10 3.43L10.46 3.99L11.64 2.98L13.02 4.36L12.01 5.54L12.57 6.90L14.12 7.03L14.12 8.97L12.57 9.10L12.01 10.46L13.02 11.64L11.64 13.02L10.46 12.01L9.10 12.57L8.97 14.12L7.03 14.12L6.90 12.57L5.54 12.01L4.36 13.02L2.98 11.64L3.99 10.46L3.43 9.10L1.88 8.97L1.88 7.03L3.43 6.90L3.99 5.54L2.98 4.36L4.36 2.98L5.54 3.99Z" stroke="currentColor" stroke-linejoin="round"/><circle cx="8" cy="8" r="2" stroke="currentColor"/>"#,
};
pub static START: Icon = Icon {
    name: "peekwire-start",
    view: 16.,
    body: r#"<path d="M5 3.5V12.5L12.5 8L5 3.5Z" fill="currentColor" stroke="currentColor" stroke-linejoin="round"/>"#,
};
pub static STOP: Icon = Icon {
    name: "peekwire-stop",
    view: 16.,
    body: r#"<rect x="4" y="4" width="8" height="8" rx="1.5" fill="currentColor"/>"#,
};
pub static UPDATE: Icon = Icon {
    name: "peekwire-update",
    view: 16.,
    body: r#"<circle cx="8" cy="8" r="6" stroke="currentColor"/><path d="M8 5V11M5.5 8.5L8 11L10.5 8.5" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub static MESSAGE: Icon = Icon {
    name: "peekwire-message",
    view: 16.,
    body: r#"<path d="M3.5 3H12.5A1.5 1.5 0 0 1 14 4.5V9.5A1.5 1.5 0 0 1 12.5 11H8L5 13.5V11H3.5A1.5 1.5 0 0 1 2 9.5V4.5A1.5 1.5 0 0 1 3.5 3Z" stroke="currentColor" stroke-linejoin="round"/>"#,
};
pub static TRASH: Icon = Icon {
    name: "peekwire-trash",
    view: 16.,
    body: r#"<path d="M3 4.5H13M6.5 4.5V3H9.5V4.5M4.5 4.5L5 13H11L11.5 4.5M7 7V10.5M9 7V10.5" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub static PHONE: Icon = Icon {
    name: "peekwire-phone",
    view: 16.,
    body: r#"<rect x="4.5" y="2" width="7" height="12" rx="1.5" stroke="currentColor"/><path d="M7 12H9" stroke="currentColor" stroke-linecap="round"/>"#,
};
pub static LAPTOP: Icon = Icon {
    name: "peekwire-laptop",
    view: 16.,
    body: r#"<rect x="3" y="3.5" width="10" height="7" rx="1.2" stroke="currentColor"/><path d="M1.5 12.5H14.5" stroke="currentColor" stroke-linecap="round"/>"#,
};
pub static GLOBE: Icon = Icon {
    name: "peekwire-globe",
    view: 16.,
    body: r#"<circle cx="8" cy="8" r="5.5" stroke="currentColor"/><ellipse cx="8" cy="8" rx="2.5" ry="5.5" stroke="currentColor"/><path d="M2.5 8H13.5" stroke="currentColor"/>"#,
};
pub static LIST: Icon = Icon {
    name: "peekwire-list",
    view: 16.,
    body: r#"<path d="M3 4.5H13M3 8H13M3 11.5H13" stroke="currentColor" stroke-linecap="round"/>"#,
};
pub static PIN: Icon = Icon {
    name: "peekwire-pin",
    view: 16.,
    body: r#"<path d="M5.5 2.5H10.5M6.5 2.5V6.5L4.5 9.5H11.5L9.5 6.5V2.5M8 9.5V13.5" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub static MOCK: Icon = Icon {
    name: "peekwire-mock",
    view: 16.,
    body: r#"<path d="M6 3.5L2.5 7L6 10.5M2.5 7H10A3.5 3.5 0 0 1 13.5 10.5V12.5" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub static BREAKPOINT: Icon = Icon {
    name: "peekwire-breakpoint",
    view: 16.,
    body: r#"<path d="M3.5 4.5H10L13.5 8L10 11.5H3.5A1 1 0 0 1 2.5 10.5V5.5A1 1 0 0 1 3.5 4.5Z" stroke="currentColor" stroke-linejoin="round"/>"#,
};
pub static COMPARE: Icon = Icon {
    name: "peekwire-compare",
    view: 16.,
    body: r#"<path d="M8 2.5V13.5M6 4.5H3.5A1 1 0 0 0 2.5 5.5V10.5A1 1 0 0 0 3.5 11.5H6M10 4.5H12.5A1 1 0 0 1 13.5 5.5V10.5A1 1 0 0 1 12.5 11.5H10" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub static EDIT: Icon = Icon {
    name: "peekwire-edit",
    view: 16.,
    body: r#"<path d="M3 13L3.5 10.5L10.5 3.5L12.5 5.5L5.5 12.5L3 13Z" stroke="currentColor" stroke-linejoin="round"/>"#,
};
pub static LINK: Icon = Icon {
    name: "peekwire-link",
    view: 16.,
    body: r#"<path d="M6.5 9.5L9.5 6.5M7.5 4.5L9 3A2.8 2.8 0 0 1 13 7L11.5 8.5M8.5 11.5L7 13A2.8 2.8 0 0 1 3 9L4.5 7.5" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub static TERMINAL: Icon = Icon {
    name: "peekwire-terminal",
    view: 16.,
    body: r#"<rect x="2" y="3" width="12" height="10" rx="2" stroke="currentColor"/><path d="M4.5 6L6.5 8L4.5 10M8 10H11" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub static EXPORT: Icon = Icon {
    name: "peekwire-export",
    view: 16.,
    body: r#"<path d="M8 10V2.5M5 5.5L8 2.5L11 5.5M2.5 9.5V12.5A1 1 0 0 0 3.5 13.5H12.5A1 1 0 0 0 13.5 12.5V9.5" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
