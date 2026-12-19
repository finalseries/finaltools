//! 04-preferences' 退出 in 03's table (its REQ-407): its row, found by its lookup names, with no confirm step and no
//! power call, placed before 设置 so 设置 stays the last row.

use ft_actions_core::registry::{Builtin, Named, NAMED};

#[test]
fn quit_row() {
    let row = Named::Quit.row();
    assert_eq!((row.action, row.id, row.display, row.confirm), (Named::Quit, "quit", "退出 FinalTools", false));
    assert_eq!(row.names, ["退出 FinalTools", "Quit FinalTools", "Exit FinalTools", "退出", "Quit", "Exit"]);
    assert_eq!(row.english(), "Quit FinalTools");
    assert_eq!(Named::Quit.power(), None);
    assert_eq!(Named::from_id("quit"), Some(Named::Quit));
    assert_eq!(Builtin::from_id("quit"), Some(Builtin::Named(Named::Quit)));
    assert_eq!(NAMED.len(), 13);
    assert_eq!(NAMED[NAMED.len() - 2].action, Named::Quit);
    assert_eq!(NAMED.last().map(|r| r.action), Some(Named::Settings), "设置 stays last");
}
