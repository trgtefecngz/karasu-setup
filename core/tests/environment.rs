//! Alone in its process, because it changes the environment.

use karasu_setup_core::places::{clean_environment, Places};

#[test]
fn the_environment_does_not_choose_the_folders() {
    let before = Places::real();
    assert!(before.program_files.is_dir() && before.start_menu.is_dir());
    for v in ["SystemDrive", "ProgramData", "ProgramFiles", "SystemRoot", "windir", "ALLUSERSPROFILE", "PUBLIC"] {
        std::env::set_var(v, r"C:\Users\Public\elsewhere");
    }
    std::env::set_var("SLINT_SCALE_FACTOR", "x");
    let after = Places::real();
    assert_eq!(before.program_files, after.program_files);
    assert_eq!(before.program_data, after.program_data);
    assert_eq!(before.start_menu, after.start_menu);
    clean_environment();
    assert!(std::env::var_os("SLINT_SCALE_FACTOR").is_none());
    assert!(std::env::var_os("ALLUSERSPROFILE").is_none());
    assert_eq!(std::env::var_os("ProgramData").unwrap(), after.program_data.as_os_str());
}
