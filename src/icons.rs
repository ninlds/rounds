//! Line icons on a 16-point grid.

use rune::Icon;

macro_rules! icons {
    ($($id:ident $name:literal $path:literal)*) => {$(
        pub static $id: Icon = Icon {
            name: $name,
            view: 16.0,
            body: concat!(
                r#"<path fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" d=""#,
                $path, r#""/>"#
            ),
        };
    )*};
}

icons! {
    GLOBE "rounds-globe" "M14 8A6 6 0 1 1 2 8a6 6 0 0 1 12 0zM2 8h12M8 2c3.2 3.5 3.2 8.5 0 12M8 2C4.8 5.5 4.8 10.5 8 14"
    SLIDERS "rounds-sliders" "M2 5h6M12 5h2M2 11h2M8 11h6M12 5a2 2 0 1 1-4 0 2 2 0 0 1 4 0zM8 11a2 2 0 1 1-4 0 2 2 0 0 1 4 0z"
    BACK "rounds-back" "M10 3.5L5.5 8l4.5 4.5"
    CROSS "rounds-cross" "M4.5 4.5l7 7M11.5 4.5l-7 7"
    LOCK "rounds-lock" "M4.5 7.5h7a1 1 0 0 1 1 1v4a1 1 0 0 1-1 1h-7a1 1 0 0 1-1-1v-4a1 1 0 0 1 1-1zM5.5 7.5V5.6a2.5 2.5 0 0 1 5 0v1.9"
    DOWN "rounds-down" "M4.5 6.5L8 10l3.5-3.5"
}
