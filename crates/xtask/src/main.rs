//! Project tasks: `cargo gen-pot` regenerates `po/file-imperator.pot`.

use std::{
	env,
	error::Error,
	path::{Path, PathBuf},
	process::ExitCode,
};

fn project_root() -> PathBuf {
	Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap().to_path_buf()
}

fn gen_pot() -> Result<(), Box<dyn Error>> {
	let root = project_root();
	patois_build::gen_pot(&root, root.join("po"), "file-imperator")?;
	println!("wrote po/file-imperator.pot");
	Ok(())
}

fn main() -> ExitCode {
	if env::args().nth(1).as_deref() != Some("gen-pot") {
		println!("Tasks:");
		println!("	gen-pot    Regenerate po/file-imperator.pot from all translatable crates");
		return ExitCode::SUCCESS;
	}
	let result = gen_pot();
	if let Err(error) = result {
		eprintln!("Error: {error}");
		return ExitCode::FAILURE;
	}
	ExitCode::SUCCESS
}
