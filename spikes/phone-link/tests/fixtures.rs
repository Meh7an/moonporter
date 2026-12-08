//! Checks that every committed motion fixture keeps the CSV format later milestones read.

use std::{fs, path::Path};

const HEADER: &str = "t_us,sensor,x,y,z";
const MIN_SAMPLES_PER_SENSOR: usize = 1000;

fn check_fixture(path: &Path) {
    let text = fs::read_to_string(path).expect("fixture is readable UTF-8");
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some(HEADER), "{}", path.display());
    let (mut last_t_us, mut accelerometer, mut gyroscope) = (0_u64, 0_usize, 0_usize);
    for line in lines {
        let fields: Vec<&str> = line.split(',').collect();
        assert_eq!(fields.len(), 5, "{}: {line}", path.display());
        let t_us: u64 = fields[0].parse().expect("t_us is an unsigned integer");
        assert!(
            t_us >= last_t_us,
            "{}: time goes backwards at {line}",
            path.display()
        );
        last_t_us = t_us;
        match fields[1] {
            "a" => accelerometer += 1,
            "g" => gyroscope += 1,
            other => panic!("{}: unknown sensor {other}", path.display()),
        }
        for value in &fields[2..] {
            let value: f32 = value.parse().expect("axis value is a float");
            assert!(value.is_finite(), "{}: {line}", path.display());
        }
    }
    assert!(
        accelerometer >= MIN_SAMPLES_PER_SENSOR,
        "{}",
        path.display()
    );
    assert!(gyroscope >= MIN_SAMPLES_PER_SENSOR, "{}", path.display());
}

#[test]
fn test_fixtures_all_files_follow_the_csv_format() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures");
    let mut checked = 0;
    for entry in fs::read_dir(&folder).expect("fixtures folder exists") {
        let path = entry.expect("folder entry is readable").path();
        if path.extension().is_some_and(|extension| extension == "csv") {
            check_fixture(&path);
            checked += 1;
        }
    }
    assert!(
        checked >= 2,
        "expected at least two fixtures, found {checked}"
    );
}
