//! `argus init`.

use std::path::Path;
use std::process::ExitCode;

use crate::output::{OK, PATH, STRONG, failed, styled};

pub(crate) fn run() -> ExitCode {
    match argus_core::project::init(Path::new(".")) {
        Ok(argus_dir) => {
            anstream::println!(
                "{} initialized {}\n  edit {} to pick your provider/model\n  \
                 example test: {}\n  then: {}",
                styled(OK, "✓"),
                styled(STRONG, argus_dir.display()),
                styled(PATH, ".argus/config.yaml"),
                styled(PATH, ".argus/notepad.test.yaml"),
                styled(STRONG, "argus run"),
            );
            ExitCode::SUCCESS
        }
        Err(error) => failed(format_args!("this project can't be set up: {error}")),
    }
}
