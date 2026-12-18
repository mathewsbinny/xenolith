//! What the restored stages ran on in the suite (round ONS-RESTORE-1), vendored from suite commit `269b67f0^` so the
//! stages keep their exact bytes: CPython's text and number rules (`bc2_pyrt`), DbxEdit's and FbrbTool's command lines
//! in process (`bc2_tools`), the APT graft and Pillow's picture operations (`bc2_menu`), the shader database merge
//! command (`bc2_convert::shadercmd`), and the name-based GUIDs (`bc2_formats::guid`). The formats themselves are
//! xenolith's (`frostbite_core`, `x360_frostbite`, `x360_frostbite_shaders`), which the suite already re-exported.

#![allow(
    dead_code,
    unreachable_pub,
    missing_docs,
    clippy::all,
    clippy::pedantic,
    clippy::nursery,
    reason = "vendored as the suite had them; only the parts the stages call are used"
)]

pub mod bundles;
pub mod dbxedit;
pub mod fbrbtool;
pub mod graft;
pub mod guard;
pub mod guid;
pub mod menu_error;
pub mod pil;
pub mod pyrt;
pub mod shadercmd;
pub mod shaderdb_merge;
pub mod unpack;
