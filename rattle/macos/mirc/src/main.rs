// SPDX-License-Identifier: GPL-3.0-only

//! Compiles Rattle's MIR to C.
//!
//! ```text
//! mirc needs BATCH...                        prints the ids of the built-in items to define
//! mirc compile MAIN DEPTH FOLDER BATCH...    writes the program as C files
//! mirc crate NAME FOLDER MIR...              the same, for the crate NAME's `main`
//! mirc program FOLDER MIR                    the same, for a program that has a verdict
//! ```
//!
//! A batch is a file that the reference front end's `stage0.sh` made: a `Translated`, or a list of
//! definitions. MAIN is the id of `main`, and DEPTH is `max_type_depth`. A MIR is a file that the
//! compiler's `mir` step wrote, one for each crate, or for `program`, the one that `verdict --mir` wrote.

mod binary;
mod emit;
// Some parts of MIR make no difference to the C, such as the orderings of atomics, which are all the strongest.
#[allow(dead_code)]
mod mir;
mod program;
mod text;
mod types;

use std::path::Path;
use std::process::ExitCode;

fn read(files: &[String], program: &mut mir::Program) -> Result<(), String> {
    for file in files {
        let bytes = std::fs::read(file).map_err(|why| format!("{file}: {why}"))?;
        if binary::is_binary(&bytes) {
            binary::read(&bytes, program).map_err(|why| format!("{file}: {why}"))?;
            continue;
        }
        let text = String::from_utf8(bytes).map_err(|why| format!("{file}: {why}"))?;
        let tree = text::parse(&text).map_err(|why| format!("{file}: {why}"))?;
        let mut decoder = text::Decoder { program };
        let read = match &tree {
            text::Tree::List(items) => items.iter().try_for_each(|it| decoder.define(it)),
            _ => decoder.batch(&tree),
        };
        read.map_err(|why| format!("{file}: {why}"))?;
    }
    program.find_c_pointers();
    Ok(())
}

/// Writes the program, and gives how many functions it needs that have no code.
fn write(program: mir::Program, main: mir::Id, folder: &str) -> Result<usize, String> {
    if !program.functions.contains_key(&main) {
        return Err("there is no `main` that returns a `u8` or an `ExitCode`".into());
    }
    let mut whole = program::Whole::new(program);
    whole.write(main, Path::new(folder)).map_err(|why| format!("{folder}: {why}"))?;
    Ok(whole.stubs.len())
}

/// Writes a program that can't do without any of its functions.
fn write_whole(program: mir::Program, main: mir::Id, folder: &str) -> Result<(), String> {
    match write(program, main, folder)? {
        0 => Ok(()),
        count => Err(format!("{count} functions that the program may call can't be compiled for this Mac")),
    }
}

fn run(arguments: &[String]) -> Result<(), String> {
    let mut program = mir::Program { max_type_depth: 128, ..Default::default() };
    match arguments {
        [command, files @ ..] if command == "needs" => {
            read(files, &mut program)?;
            for id in program.ids.all() {
                let is_defined = program.types.contains_key(&id)
                    || program.impls.contains_key(&id)
                    || program.functions.contains_key(&id);
                if !is_defined && program::is_built_in(program.ids.name(id)) {
                    println!("{}", program.ids.name(id));
                }
            }
            Ok(())
        }
        [command, main, depth, folder, files @ ..] if command == "compile" => {
            program.max_type_depth = depth.parse().map_err(|_| format!("{depth} isn't a depth"))?;
            read(files, &mut program)?;
            let main = program.ids.intern(main);
            // stage0.sh compares these with those that it expects, in the file `stubs`.
            write(program, main, folder).map(|_| ())
        }
        [command, name, folder, files @ ..] if command == "crate" => {
            read(files, &mut program)?;
            let main = binary::child(Some(binary::child(None, name)), "main");
            let main = program.ids.intern(&main.to_string());
            write_whole(program, main, folder)
        }
        [command, folder, file] if command == "program" => {
            let bytes = std::fs::read(file).map_err(|why| format!("{file}: {why}"))?;
            let main = binary::read_program(&bytes, &mut program).map_err(|why| format!("{file}: {why}"))?;
            program.find_c_pointers();
            write_whole(program, main, folder)
        }
        _ => Err("usage: mirc needs BATCH... | mirc compile MAIN DEPTH FOLDER BATCH... | mirc crate NAME FOLDER MIR... | mirc program FOLDER MIR".into()),
    }
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    // MIR nests deeply, and this recurses on it.
    let work = std::thread::Builder::new().stack_size(1 << 30).spawn(move || run(&arguments));
    let result = match work.map(std::thread::JoinHandle::join) {
        Ok(Ok(result)) => result,
        Ok(Err(_)) => return ExitCode::from(101),
        Err(why) => Err(why.to_string()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("mirc: {why}");
            ExitCode::FAILURE
        }
    }
}
