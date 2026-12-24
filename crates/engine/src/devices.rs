//! Real sizes of things people print holders for, so the AI never has to guess them.
//! From the makers' own pages (Apple, Samsung, Google), December 2026: height, width, thickness in mm, weight in grams.

struct Phone(&'static str, [f32; 3], u16);
#[rustfmt::skip]
const PHONES: &[Phone] = &[
    Phone("iPhone 18 Pro Max", [163.4, 78.0, 8.75], 249), Phone("iPhone 18 Pro", [150.0, 71.9, 8.75], 211),
    Phone("iPhone 17 Pro Max", [163.4, 78.0, 8.75], 233), Phone("iPhone 17 Pro", [150.0, 71.9, 8.75], 206),
    Phone("iPhone Air", [156.2, 74.7, 5.64], 165), Phone("iPhone 17e", [146.7, 71.5, 7.8], 169), Phone("iPhone 17", [149.6, 71.5, 7.95], 177),
    Phone("iPhone 16 Pro Max", [163.0, 77.6, 8.25], 227), Phone("iPhone 16 Pro", [149.6, 71.5, 8.25], 199),
    Phone("iPhone 16 Plus", [160.9, 77.8, 7.8], 199), Phone("iPhone 16e", [146.7, 71.5, 7.8], 167), Phone("iPhone 16", [147.6, 71.6, 7.8], 170),
    Phone("iPhone 15 Pro Max", [159.9, 76.7, 8.25], 221), Phone("iPhone 15 Pro", [146.6, 70.6, 8.25], 187),
    Phone("iPhone 15 Plus", [160.9, 77.8, 7.8], 201), Phone("iPhone 15", [147.6, 71.6, 7.8], 171),
    Phone("iPhone 14 Pro Max", [160.7, 77.6, 7.85], 240), Phone("iPhone 14 Pro", [147.5, 71.5, 7.85], 206),
    Phone("iPhone 14 Plus", [160.8, 78.1, 7.8], 203), Phone("iPhone 14", [146.7, 71.5, 7.8], 172),
    Phone("Galaxy S26 Ultra", [163.6, 78.1, 7.9], 214), Phone("Galaxy S26 Plus", [158.4, 75.8, 7.3], 190), Phone("Galaxy S26", [149.6, 71.7, 7.2], 167),
    Phone("Pixel 11 Pro XL", [162.7, 76.5, 8.5], 226), Phone("Pixel 11 Pro", [152.7, 71.9, 8.4], 204),
];

/// Foldables have two shapes. Name, closed, open, weight.
const FOLDING: &[(&str, [f32; 3], [f32; 3], u16)] = &[
    ("iPhone Duo", [117.8, 84.1, 11.3], [117.8, 164.6, 5.2], 254),
    ("Galaxy Z Fold8", [123.9, 81.9, 9.7], [123.9, 161.4, 4.5], 201),
    ("Galaxy Z Flip8", [85.7, 75.4, 13.1], [166.9, 75.4, 6.1], 180),
];

/// What people type, and what they mean.
const ALSO: &[(&str, &str)] = &[
    ("iphone fold", "iphone duo"), ("iphone flod", "iphone duo"), ("iphone ultra", "iphone duo"), ("folding iphone", "iphone duo"), ("foldable iphone", "iphone duo"),
    ("promax", "pro max"), ("i phone", "iphone"), ("s26+", "s26 plus"), ("z fold 8", "z fold8"), ("z flip 8", "z flip8"),
];

fn simple(s: &str) -> String {
    let mut out = String::from(" ");
    for c in s.to_lowercase().chars() {
        if c.is_alphanumeric() || c == '+' {
            out.push(c);
        } else if !out.ends_with(' ') {
            out.push(' ');
        }
    }
    out + " "
}

/// One line of facts for every device the text names, and general phone sizes when it only says “phone”.
pub fn facts(text: &str) -> Vec<String> {
    let mut t = simple(text);
    for (a, b) in ALSO {
        t = t.replace(a, b);
    }
    let mut out = vec![];
    let mut take = |name: &str, line: String| {
        // Samsung's and Google's phones are often named without the family: “S26 Ultra”.
        let full = simple(name);
        let short = full.replace(" galaxy ", " ");
        for n in [full, short] {
            if t.contains(&n) {
                // Gone from the text, so “iPhone 16 Pro” is not found again inside “iPhone 16 Pro Max”.
                t = t.replace(&n, " # ");
                out.push(line);
                return;
            }
        }
    };
    let size = |s: &[f32; 3]| format!("{} high × {} wide × {} thick", s[0], s[1], s[2]);
    for (name, closed, open, g) in FOLDING {
        take(name, format!("{name}: closed {}; open {}; {g} g. It folds, so say in NOTES which way it is held.", size(closed), size(open)));
    }
    // Longer names come first in the list for the same reason.
    for Phone(name, s, g) in PHONES {
        take(name, format!("{name}: {}; {g} g.", size(s)));
    }
    if out.is_empty() && ["phone", "iphone", "galaxy", "pixel", "smartphone"].iter().any(|w| t.contains(&format!(" {w} "))) {
        out.push("No listed phone model was named. Large phones today are up to 164 high × 78 wide × 9 thick and weigh up to 250 g; make it fit those, and make the width and thickness adjustable.".into());
    }
    if !out.is_empty() {
        out.push("These are bare devices. Unless the person says there is no case, leave room for one: add 4 to the width and height and 3.5 to the thickness. The camera sticks out of the back by about 2 to 5, so nothing may press on it. A USB-C plug is up to 12.4 × 6.5 with a stiff cable end about 25 long behind it.".into());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::facts;

    #[test]
    fn finds_the_exact_model_and_no_other() {
        let f = facts("Make a phone stand for my iPhone 16 Pro Max, please");
        assert!(f.len() == 2 && f[0].starts_with("iPhone 16 Pro Max: 163 high × 77.6 wide × 8.25 thick"), "{f:?}");
        assert!(facts("iphone 16")[0].starts_with("iPhone 16: 147.6"));
        assert!(facts("dock for s26 ultra")[0].starts_with("Galaxy S26 Ultra"));
        assert!(facts("iPhone 16 promax")[0].starts_with("iPhone 16 Pro Max"));
    }

    #[test]
    fn understands_folding_phones_and_typos() {
        for t in ["make it fit for a iphone flod", "iPhone Duo dock", "the foldable iPhone"] {
            assert!(facts(t)[0].starts_with("iPhone Duo: closed 117.8"), "{t}");
        }
    }

    #[test]
    fn stays_quiet_about_everything_else() {
        assert!(facts("a dragon on a rock").is_empty());
        assert!(facts("a megaphone").is_empty());
        assert!(facts("a phone stand")[0].contains("adjustable"));
        // Two devices, two lines, and the note about cases.
        assert_eq!(facts("holds an iPhone 17 Pro and a Pixel 11 Pro").len(), 3);
    }
}
