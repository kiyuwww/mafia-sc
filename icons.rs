pub enum Shape {
    Fill(&'static str),
    Line(&'static str, f32),
    Both(&'static str, f32),
}

pub struct Icon(pub &'static [Shape]);

use Shape::*;

const W: f32 = 1.75;

pub static PLAY: Icon = Icon(&[Both("M8 5.6 18.6 12 8 18.4Z", 2.6)]);
pub static PAUSE: Icon = Icon(&[
    Fill("M7.4 4h1.7a1.5 1.5 0 0 1 1.5 1.5v13a1.5 1.5 0 0 1-1.5 1.5h-1.7a1.5 1.5 0 0 1-1.5-1.5v-13a1.5 1.5 0 0 1 1.5-1.5Z"),
    Fill("M14.9 4h1.7a1.5 1.5 0 0 1 1.5 1.5v13a1.5 1.5 0 0 1-1.5 1.5h-1.7a1.5 1.5 0 0 1-1.5-1.5v-13a1.5 1.5 0 0 1 1.5-1.5Z"),
]);
pub static NEXT: Icon = Icon(&[Both("M3.4 7.2 11 12 3.4 16.8Z", 2.0), Both("M12.6 7.2 20.2 12 12.6 16.8Z", 2.0)]);
pub static PREV: Icon = Icon(&[Both("M20.6 7.2 13 12 20.6 16.8Z", 2.0), Both("M11.4 7.2 3.8 12 11.4 16.8Z", 2.0)]);

const HEART_D: &str = "M2 9.5a5.5 5.5 0 0 1 9.591-3.676.56.56 0 0 0 .818 0A5.49 5.49 0 0 1 22 9.5c0 2.29-1.5 4-3 5.5l-5.492 5.313a2 2 0 0 1-3 .019L5 15c-1.5-1.5-3-3.2-3-5.5";
pub static HEART: Icon = Icon(&[Line(HEART_D, W)]);
pub static GEAR: Icon = Icon(&[
    Line("M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2Z", W),
    Line("M12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6Z", W),
]);
pub static HEART_ON: Icon = Icon(&[Both(HEART_D, W)]);

pub static SHUFFLE: Icon = Icon(&[
    Line("m18 14 4 4-4 4", W),
    Line("m18 2 4 4-4 4", W),
    Line("M2 18h1.973a4 4 0 0 0 3.3-1.7l5.454-8.6a4 4 0 0 1 3.3-1.7H22", W),
    Line("M2 6h1.972a4 4 0 0 1 3.6 2.2", W),
    Line("M22 18h-6.041a4 4 0 0 1-3.3-1.8l-.359-.45", W),
]);
pub static REPEAT: Icon = Icon(&[
    Line("m17 2 4 4-4 4", W),
    Line("M3 11v-1a4 4 0 0 1 4-4h14", W),
    Line("m7 22-4-4 4-4", W),
    Line("M21 13v1a4 4 0 0 1-4 4H3", W),
]);
pub static REPEAT_ONE: Icon = Icon(&[
    Line("m17 2 4 4-4 4", W),
    Line("M3 11v-1a4 4 0 0 1 4-4h14", W),
    Line("m7 22-4-4 4-4", W),
    Line("M21 13v1a4 4 0 0 1-4 4H3", W),
    Line("M11 10h1v4", W),
]);

pub static HOME: Icon = Icon(&[
    Line("M15 21v-8a1 1 0 0 0-1-1h-4a1 1 0 0 0-1 1v8", W),
    Line("M3 10a2 2 0 0 1 .709-1.528l7-6a2 2 0 0 1 2.582 0l7 6A2 2 0 0 1 21 10v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z", W),
]);
pub static SEARCH: Icon = Icon(&[Line("m21 21-4.34-4.34", W), Line("M19 11a8 8 0 1 1-16 0a8 8 0 1 1 16 0Z", W)]);
pub static FEED: Icon = Icon(&[
    Line("M4.9 19.1C1 15.2 1 8.8 4.9 4.9", W),
    Line("M7.8 16.2c-2.3-2.3-2.3-6.1 0-8.5", W),
    Line("M16.2 7.8c2.3 2.3 2.3 6.1 0 8.5", W),
    Line("M19.1 4.9C23 8.8 23 15.1 19.1 19", W),
    Fill("M14 12a2 2 0 1 1-4 0a2 2 0 1 1 4 0Z"),
]);
pub static LIST: Icon = Icon(&[
    Line("M16 5H3", W),
    Line("M11 12H3", W),
    Line("M11 19H3", W),
    Line("M21 16V5", W),
    Line("M21 16a3 3 0 1 1-6 0a3 3 0 1 1 6 0Z", W),
]);
pub static USERS: Icon = Icon(&[
    Line("M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2", W),
    Line("M13 7a4 4 0 1 1-8 0a4 4 0 1 1 8 0Z", W),
    Line("M16 3.128a4 4 0 0 1 0 7.744", W),
    Line("M22 21v-2a4 4 0 0 0-3-3.87", W),
]);
pub static CLOCK: Icon = Icon(&[Line("M22 12a10 10 0 1 1-20 0a10 10 0 1 1 20 0Z", W), Line("M12 6v6l4 2", W)]);
pub static QUEUE: Icon = Icon(&[
    Line("M3 6h18", W),
    Line("M3 12h11", W),
    Line("M3 18h11", W),
    Both("M17.5 12.8 21.6 15.4 17.5 18Z", 1.4),
]);
pub static VOL_HI: Icon = Icon(&[
    Both("M11 5 6.6 8.8H3.2v6.4h3.4L11 19Z", W),
    Line("M15.5 9a4.5 4.5 0 0 1 0 6", W),
    Line("M18.6 6a9 9 0 0 1 0 12", W),
]);
pub static VOL_LO: Icon = Icon(&[Both("M11 5 6.6 8.8H3.2v6.4h3.4L11 19Z", W), Line("M15.5 9a4.5 4.5 0 0 1 0 6", W)]);
pub static VOL_OFF: Icon = Icon(&[
    Both("M11 5 6.6 8.8H3.2v6.4h3.4L11 19Z", W),
    Line("m21.5 9.5-5 5", W),
    Line("m16.5 9.5 5 5", W),
]);
pub static LEFT: Icon = Icon(&[Line("m15 18-6-6 6-6", 2.0)]);
pub static RIGHT: Icon = Icon(&[Line("m9 18 6-6-6-6", 2.0)]);
pub static DOWN: Icon = Icon(&[Line("m6 9 6 6 6-6", 2.0)]);
pub static CLOSE: Icon = Icon(&[Line("M18 6 6 18", 2.0), Line("m6 6 12 12", 2.0)]);
pub static MORE: Icon = Icon(&[
    Fill("M7 12a1.7 1.7 0 1 1-3.4 0a1.7 1.7 0 1 1 3.4 0Z"),
    Fill("M13.7 12a1.7 1.7 0 1 1-3.4 0a1.7 1.7 0 1 1 3.4 0Z"),
    Fill("M20.4 12a1.7 1.7 0 1 1-3.4 0a1.7 1.7 0 1 1 3.4 0Z"),
]);
pub static PLUS: Icon = Icon(&[Line("M5 12h14", W), Line("M12 5v14", W)]);
pub static CHECK: Icon = Icon(&[Line("M20 6 9 17l-5-5", 2.0)]);
pub static LINK: Icon = Icon(&[
    Line("M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71", W),
    Line("M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71", W),
]);
pub static OPEN: Icon = Icon(&[
    Line("M15 3h6v6", W),
    Line("M10 14 21 3", W),
    Line("M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6", W),
]);
pub static USER: Icon = Icon(&[Line("M19 21v-2a4 4 0 0 0-4-4H9a4 4 0 0 0-4 4v2", W), Line("M16 7a4 4 0 1 1-8 0a4 4 0 1 1 8 0Z", W)]);
pub static LOGOUT: Icon = Icon(&[
    Line("m16 17 5-5-5-5", W),
    Line("M21 12H9", W),
    Line("M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4", W),
]);
pub static NEXT_UP: Icon = Icon(&[Line("M3 6h18", W), Line("M3 12h9", W), Line("M3 18h9", W), Line("M18 11v8", W), Line("m15 14 3-3 3 3", W)]);
pub static MUSIC: Icon = Icon(&[
    Line("M9 18V5l12-2v13", W),
    Line("M9 18a3 3 0 1 1-6 0a3 3 0 1 1 6 0Z", W),
    Line("M21 16a3 3 0 1 1-6 0a3 3 0 1 1 6 0Z", W),
]);
pub static RETRY: Icon = Icon(&[
    Line("M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8", W),
    Line("M21 3v5h-5", W),
    Line("M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16", W),
    Line("M8 16H3v5", W),
]);
pub static WIN_MIN: Icon = Icon(&[Line("M5 12h14", 1.6)]);
pub static WIN_MAX: Icon = Icon(&[Line("M7.5 5.5h9a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2h-9a2 2 0 0 1-2-2v-9a2 2 0 0 1 2-2Z", 1.6)]);
pub static WIN_RESTORE: Icon = Icon(&[
    Line("M7 8.5h6.5a2 2 0 0 1 2 2V17a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2v-6.500a2 2 0 0 1 2-2Z", 1.6),
    Line("M9 5h7a3 3 0 0 1 3 3v7", 1.6),
]);
pub static MARK: Icon = Icon(&[
    Line("M4 10.500v3", 2.4),
    Line("M8 7.500v9", 2.4),
    Line("M12 4v16", 2.4),
    Line("M16 8.500v7", 2.4),
    Line("M20 10.500v3", 2.4),
]);
