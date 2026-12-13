//! Parity-style tests for the level filter, formatting and capture plumbing.
//! Global logger state is shared per process -> all scenarios run in ONE test
//! function under a mutex (cargo runs test functions in parallel threads).

use gta_log::{install_capture, reset, set_cycle_source, set_level, set_module_filter, Level};

static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn parse_level_is_pure() {
    assert_eq!(Level::parse("TRACE"), Some(Level::Trace));
    assert_eq!(Level::parse(" warn "), Some(Level::Warn));
    assert_eq!(Level::parse("warning"), Some(Level::Warn));
    assert_eq!(Level::parse("Off"), Some(Level::Off));
    assert_eq!(Level::parse("3"), Some(Level::Info));
    assert_eq!(Level::parse("nonsense"), None);
}

#[test]
fn level_filter_format_cycle_and_module() {
    let _g = TEST_LOCK.lock().unwrap();
    reset();
    let cap = install_capture();

    // Default-anchored scenario: level Info suppresses debug/trace.
    set_level(Level::Info);
    gta_log::gtrace!("trace hidden");
    gta_log::gdebug!("debug hidden");
    gta_log::ginfo!("info shown {}", 42);
    gta_log::gwarn!("warn shown");
    gta_log::gerror!("error shown");
    let text = cap.text();
    assert!(text.contains("[INFO]"), "{text}");
    assert!(text.contains("info shown 42"), "{text}");
    assert!(text.contains("[WARN]"), "{text}");
    assert!(text.contains("[ERROR]"), "{text}");
    assert!(!text.contains("trace hidden"), "{text}");
    assert!(!text.contains("debug hidden"), "{text}");

    // Trace lets everything through.
    set_level(Level::Trace);
    gta_log::gtrace!("now visible");
    gta_log::gdebug!("also visible");
    assert!(cap.text().contains("now visible"), "{}", cap.text());
    assert!(cap.text().contains("also visible"), "{}", cap.text());

    // Cycle-counter prefix.
    set_cycle_source(Some(|| 1234));
    gta_log::ginfo!("with cycle");
    assert!(cap.text().contains("[INFO c=1234]"), "{}", cap.text());
    set_cycle_source(None);

    // Module filter: this test binary's module path does not contain "cpu".
    reset();
    let cap2 = install_capture();
    set_level(Level::Trace);
    set_module_filter(Some("cpu"));
    gta_log::ginfo!("filtered out by module");
    assert_eq!(cap2.text(), "", "{}", cap2.text());

    // Off suppresses even errors.
    reset();
    let cap3 = install_capture();
    set_level(Level::Off);
    gta_log::gerror!("should not appear");
    assert_eq!(cap3.text(), "", "{}", cap3.text());

    reset();
}
