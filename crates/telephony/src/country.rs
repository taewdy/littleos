//! Country calling code of a SIM, from the first three digits of its IMSI.
//! Covers large networks where the relation is unambiguous. For any other SIM
//! numbers are compared as they are written.
//!
//! Mobile country codes: ITU-T E.212 list, position on 1 February 2017 (Annex to
//! Operational Bulletin 1117). Calling codes: ITU-T E.164 list, position on 15
//! December 2016 (Annex to Operational Bulletin 1114).

const CODES: [(u16, u16, u16); 53] = [
    // First and last mobile country code, calling code.
    (202, 202, 30),  // Greece
    (204, 204, 31),  // Netherlands
    (206, 206, 32),  // Belgium
    (208, 208, 33),  // France
    (214, 214, 34),  // Spain
    (216, 216, 36),  // Hungary
    (222, 222, 39),  // Italy
    (226, 226, 40),  // Romania
    (228, 228, 41),  // Switzerland
    (230, 230, 420), // Czech Republic
    (231, 231, 421), // Slovakia
    (232, 232, 43),  // Austria
    (234, 235, 44),  // United Kingdom
    (238, 238, 45),  // Denmark
    (240, 240, 46),  // Sweden
    (242, 242, 47),  // Norway
    (244, 244, 358), // Finland
    (250, 250, 7),   // Russia
    (255, 255, 380), // Ukraine
    (260, 260, 48),  // Poland
    (262, 262, 49),  // Germany
    (268, 268, 351), // Portugal
    (272, 272, 353), // Ireland
    (302, 302, 1),   // Canada
    (310, 316, 1),   // United States
    (334, 334, 52),  // Mexico
    (404, 406, 91),  // India
    (410, 410, 92),  // Pakistan
    (413, 413, 94),  // Sri Lanka
    (420, 420, 966), // Saudi Arabia
    (424, 424, 971), // United Arab Emirates
    (425, 425, 972), // Israel
    (440, 441, 81),  // Japan
    (450, 450, 82),  // Korea
    (452, 452, 84),  // Viet Nam
    (454, 454, 852), // Hong Kong
    (460, 461, 86),  // China
    (466, 466, 886), // Taiwan
    (470, 470, 880), // Bangladesh
    (502, 502, 60),  // Malaysia
    (505, 505, 61),  // Australia
    (510, 510, 62),  // Indonesia
    (515, 515, 63),  // Philippines
    (520, 520, 66),  // Thailand
    (525, 525, 65),  // Singapore
    (530, 530, 64),  // New Zealand
    (602, 602, 20),  // Egypt
    (621, 621, 234), // Nigeria
    (639, 639, 254), // Kenya
    (655, 655, 27),  // South Africa
    (722, 722, 54),  // Argentina
    (724, 724, 55),  // Brazil
    (730, 730, 56),  // Chile
];

/// `None` for test networks and countries that are not listed.
pub fn calling_code(imsi: &str) -> Option<u16> {
    let mobile: u16 = imsi.get(..3)?.parse().ok()?;
    let found = CODES.iter().find(|c| (c.0..=c.1).contains(&mobile))?;
    Some(found.2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_and_unknown_sims() {
        for (imsi, code) in [
            ("505010000000001", Some(61)),
            ("450050000000001", Some(82)),
            ("310260000000001", Some(1)),
            ("316010000000001", Some(1)),
            ("317010000000001", None),
            // The test network belongs to no country.
            ("001010000000001", None),
            ("999990000000001", None),
            ("50", None),
            ("", None),
        ] {
            assert_eq!(calling_code(imsi), code, "{imsi}");
        }
    }

    #[test]
    fn the_table_is_ordered_and_its_codes_exist() {
        assert!(CODES.iter().all(|c| c.0 <= c.1));
        assert!(CODES.windows(2).all(|w| w[0].1 < w[1].0));
        for (.., code) in CODES {
            assert!(littleos_proto::number::is_country_code(code), "{code}");
        }
    }
}
