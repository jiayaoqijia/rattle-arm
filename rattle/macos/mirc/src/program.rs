// SPDX-License-Identifier: GPL-3.0-only

//! Finds all that a program needs, with every generic argument filled in, and writes it as C files.

use crate::emit::{self, Held, Signature, Uses};
use crate::mir::*;
use crate::types::*;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write;
use std::path::Path;
use std::rc::Rc;

/// Something with a name in the C.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Item {
    Type(Con),
    Function(u32),
    Static(Id),
    ThreadLocal(Id),
    Table(Con),
    SystemCall(String, usize),
    /// A function of another language.
    Foreign(Id),
    /// What other languages call to run a function of ours.
    Callback(Id),
}

struct Instance {
    id: Id,
    arguments: Box<[Con]>,
    written: Option<emit::Written>,
}

pub struct Whole {
    pub types: Types,
    functions: Vec<Instance>,
    numbers: HashMap<(Id, Box<[Con]>), u32>,
    /// How many copies each function has with a type argument that nests deeply.
    deep: HashMap<Id, usize>,
    tables: Vec<Con>,
    has_table: HashSet<Con>,
    tables_by_trait: HashMap<Id, Vec<Con>>,
    statics: Vec<Id>,
    has_static: HashSet<Id>,
    thread_locals: BTreeSet<Id>,
    /// The functions that have no code, so a call of one aborts.
    pub stubs: BTreeSet<Id>,
    /// The definitions of the functions that other languages can call.
    pub callbacks: BTreeMap<Id, (String, Uses)>,
    warnings: BTreeMap<String, usize>,
}

/// A static's bytes, and the addresses among them.
#[derive(Default)]
struct Data {
    bytes: Vec<(u64, Vec<u8>)>,
    addresses: Vec<(u64, String)>,
}

impl Data {
    fn put(&mut self, at: u64, bytes: &[u8]) {
        if bytes.iter().all(|it| *it == 0) {
            return;
        }
        match self.bytes.last_mut() {
            Some((start, last)) if *start + last.len() as u64 == at => last.extend_from_slice(bytes),
            _ => self.bytes.push((at, bytes.to_vec())),
        }
    }
}

/// One C file's text, and what it refers to.
#[derive(Default)]
struct DataFile {
    text: String,
    uses: Uses,
}

/// A function that calls itself at larger types has a copy for each, up to the limit on their depth. This
/// many copies at types this deep mean that there are exponentially many.
const DEEP: u32 = 12;
const MOST_DEEP: usize = 50_000;

/// A function this short is written in each file that calls it, so that clang can inline it there.
const SHORT: usize = 2500;

/// About how much text goes in one file.
const FILE_SIZE: usize = 1 << 20;

impl Whole {
    pub fn new(program: Program) -> Whole {
        Whole {
            types: Types::new(Rc::new(program)),
            functions: Vec::new(),
            numbers: HashMap::new(),
            deep: HashMap::new(),
            tables: Vec::new(),
            has_table: HashSet::new(),
            tables_by_trait: HashMap::new(),
            statics: Vec::new(),
            has_static: HashSet::new(),
            thread_locals: BTreeSet::new(),
            stubs: BTreeSet::new(),
            callbacks: BTreeMap::new(),
            warnings: BTreeMap::new(),
        }
    }

    pub fn warn(&mut self, text: String) {
        *self.warnings.entry(text).or_default() += 1;
    }

    // ---- What is needed

    pub fn need_function(&mut self, id: Id, arguments: Vec<Con>) -> u32 {
        let key = (id, arguments.into_boxed_slice());
        if let Some(&number) = self.numbers.get(&key) {
            return number;
        }
        if key.1.iter().any(|it| self.types.depth(*it) > DEEP) {
            let count = self.deep.entry(id).or_default();
            *count += 1;
            if *count > MOST_DEEP {
                eprintln!(
                    "mirc: {} needs copies for too many types, each nested in another. A smaller \
                     --max-type-depth ends such a recursion sooner.",
                    self.types.program.name_of(id)
                );
                std::process::exit(1);
            }
        }
        let number = self.functions.len() as u32;
        self.functions.push(Instance { id, arguments: key.1.clone(), written: None });
        self.numbers.insert(key, number);
        number
    }

    pub fn need_table(&mut self, witness: Con) {
        if self.has_table.insert(witness) {
            self.tables.push(witness);
            if let Some((_, it, _)) = self.types.witness(witness) {
                self.tables_by_trait.entry(it.of_trait).or_default().push(witness);
            }
        }
    }

    /// How many pointers lie before the address of a witness's table.
    pub fn methods_before(&self, witness: Con) -> usize {
        self.types.witness(witness).map_or(0, |(_, it, _)| it.methods.len())
    }

    pub fn tables_of(&self, of_trait: Id) -> Vec<Con> {
        self.tables_by_trait.get(&of_trait).cloned().unwrap_or_default()
    }

    pub fn need_static(&mut self, id: Id) {
        if self.has_static.insert(id) {
            self.statics.push(id);
        }
    }

    pub fn need_thread_local(&mut self, id: Id) {
        self.thread_locals.insert(id);
    }

    /// Where one of a witness's constants is, as `Constants.antt` finds it.
    pub fn constant_of(&self, witness: Con, index: u32) -> Option<(Held, Id)> {
        let (_, it, arguments) = self.types.witness(witness)?;
        match it.constants.get(index as usize)? {
            ImplConstant::InStatic(id) => Some((Held::Static(*id), it.of_trait)),
            ImplConstant::Forwarded(parameter, _, which) => {
                self.constant_of(*arguments.get(*parameter as usize)?, *which)
            }
            ImplConstant::ConstParameter(parameter) => {
                let n = self.types.as_const(*arguments.get(*parameter as usize)?)?;
                Some((Held::Number(n), it.of_trait))
            }
        }
    }

    // ---- Functions

    fn write_function(&mut self, number: u32) {
        let Instance { id, arguments, .. } = &self.functions[number as usize];
        let (id, arguments) = (*id, arguments.clone());
        let written = emit::function(self, id, &arguments).unwrap_or_else(|_| {
            if !self.types.program.functions.contains_key(&id) {
                self.stubs.insert(id);
            }
            emit::Written {
                text: "rt_abort(TYPE_OVERFLOW);\n".into(),
                signature: Signature::empty(),
                uses: Uses::new(),
                dispatches: BTreeSet::new(),
            }
        });
        self.functions[number as usize].written = Some(written);
    }

    /// Writes every function, table and static that `main` leads to.
    fn find_all(&mut self) -> (DataFile, DataFile) {
        let (mut statics, mut tables) = (DataFile::default(), DataFile::default());
        let (mut functions_done, mut statics_done, mut tables_done) = (0, 0, 0);
        // How many tables of each trait there were when the functions that tell them apart were written.
        let mut known: HashMap<Id, usize> = HashMap::new();
        loop {
            while functions_done < self.functions.len() {
                self.write_function(functions_done as u32);
                functions_done += 1;
                if functions_done % 10_000 == 0 {
                    eprintln!("mirc: {functions_done} of {} functions", self.functions.len());
                }
            }
            if statics_done < self.statics.len() {
                self.write_static(self.statics[statics_done], &mut statics);
                statics_done += 1;
                continue;
            }
            if tables_done < self.tables.len() {
                self.write_table(self.tables[tables_done], &mut tables);
                tables_done += 1;
                continue;
            }
            let grown: BTreeSet<Id> = self
                .tables_by_trait
                .iter()
                .filter(|(id, tables)| known.get(id).copied().unwrap_or(0) < tables.len())
                .map(|(id, _)| *id)
                .collect();
            known = self.tables_by_trait.iter().map(|(id, tables)| (*id, tables.len())).collect();
            let again: Vec<u32> = (0..self.functions.len() as u32)
                .filter(|number| {
                    let written = self.functions[*number as usize].written.as_ref();
                    written.is_some_and(|it| !it.dispatches.is_disjoint(&grown))
                })
                .collect();
            if again.is_empty() {
                return (statics, tables);
            }
            for number in again {
                self.write_function(number);
            }
        }
    }

    // ---- Data

    fn write_table(&mut self, witness: Con, file: &mut DataFile) {
        let name = format!("W{}", witness.0);
        let Some((id, it, _)) = self.types.witness(witness) else {
            if let Concrete::Witness(id, _) = self.types.get(witness) {
                let name = self.types.program.name_of(*id);
                self.warn(format!("no impl {name}, whose table is used"));
            }
            let _ = writeln!(file.text, "const ptr {name}[1] = {{ 0 }};");
            return;
        };
        let mut entries = Vec::new();
        for (index, (_, own)) in it.methods.iter().enumerate() {
            let entry = match self.types.method_of(witness, index as u32, &[]) {
                Some((function, arguments)) => {
                    let definition = self.types.program.functions.get(&function).cloned();
                    // One that takes more arguments can't be called through a table.
                    let is_whole =
                        definition.is_none_or(|it| it.generics.parameter_count as usize == own.len());
                    if is_whole {
                        let number = self.need_function(function, arguments);
                        file.uses.insert(Item::Function(number));
                        format!("(ptr)F{number}")
                    } else {
                        "(ptr)rt_no_method".into()
                    }
                }
                None => "(ptr)rt_type_overflow".into(),
            };
            entries.push(entry);
        }
        entries.reverse();
        let mut constants = Vec::new();
        for index in 0..it.constants.len() as u32 {
            constants.push(match self.constant_of(witness, index) {
                Some((Held::Static(id), _)) => {
                    self.need_static(id);
                    file.uses.insert(Item::Static(id));
                    format!("(ptr)S{id}")
                }
                Some((Held::Number(n), _)) => format!("(ptr)(const u64[1]){{ {n}ull }}"),
                None => "0".into(),
            });
        }
        entries.push(match constants.is_empty() {
            true => "0".into(),
            false => format!("(ptr)(const ptr[]){{ {} }}", constants.join(", ")),
        });
        for index in 0..it.parts.len() as u32 {
            entries.push(match self.types.part_of(witness, index) {
                Some(part) => match self.types.get(part) {
                    Concrete::Witness(..) => {
                        self.need_table(part);
                        file.uses.insert(Item::Table(part));
                        format!("(ptr)(W{} + {})", part.0, self.methods_before(part))
                    }
                    Concrete::Const(_) => "0".into(),
                    _ => match self.types.layout(part) {
                        Some(it) => format!("(ptr)(const u64[2]){{ {}ull, {}ull }}", it.size, it.align),
                        None => "0".into(),
                    },
                },
                None => "0".into(),
            });
        }
        let title = self.types.program.name_of(id);
        let _ = writeln!(file.text, "/* {} */", title.replace("*/", "* /"));
        let _ = writeln!(file.text, "const ptr {name}[{}] = {{ {} }};", entries.len(), entries.join(",\n  "));
    }

    fn write_static(&mut self, id: Id, file: &mut DataFile) {
        let Some(it) = self.types.program.statics.get(&id).cloned() else {
            if self.types.program.ids.name(id) == INPUT_BOUNDS {
                let _ = writeln!(file.text, "_Alignas(16) u8 S{id}[48];");
            } else {
                let name = self.types.program.name_of(id);
                self.warn(format!("no static {name}"));
                let _ = writeln!(file.text, "const u8 S{id}[1] = {{ 0 }};");
            }
            return;
        };
        let mut environment = Environment::new();
        self.types.add_terms(&it.terms, &mut environment);
        let layout = self.types.type_in(&environment, &it.ty).and_then(|ty| self.types.layout(ty));
        let mut data = Data::default();
        let Some(layout) = layout else {
            self.warn(format!("a static {} with no layout", self.types.program.name_of(id)));
            let _ = writeln!(file.text, "const u8 S{id}[1] = {{ 0 }};");
            return;
        };
        if self.put_constant(&it.initial, &environment, 0, &mut data, &mut file.uses).is_none() {
            self.warn(format!("a static {} with no value", self.types.program.name_of(id)));
        }
        let kind = if it.writable { "" } else { "const " };
        define_data(&mut file.text, &format!("S{id}"), kind, layout.size, layout.align, data);
    }

    fn put_constant(
        &mut self,
        it: &Constant,
        environment: &Environment,
        at: u64,
        data: &mut Data,
        uses: &mut Uses,
    ) -> Option<()> {
        match it {
            Constant::Scalar(ty, bits) => {
                let ty = self.types.type_in(environment, ty)?;
                let size = self.types.size(ty)? as usize;
                // Only an uninitialized one can be larger than a number.
                data.put(at, &bits.to_le_bytes()[..size.min(16)]);
            }
            Constant::Aggregate(ty, variant, fields) => {
                let ty = self.types.type_in(environment, ty)?;
                for (index, field) in fields.iter().enumerate() {
                    let place = self.types.field(ty, *variant, index as u32)?;
                    self.put_constant(field, environment, at + place.offset, data, uses)?;
                }
                if matches!(self.types.get(ty), Concrete::Instance(..)) {
                    let shape = self.types.shape(ty)?;
                    if let Some(Some(tag)) = shape.tags.get(*variant as usize) {
                        let size = shape.tag.size as usize;
                        data.put(at + shape.tag.start as u64, &tag.to_le_bytes()[..size]);
                    }
                }
            }
            Constant::Repeat(ty, count, element) => {
                let ty = self.types.type_in(environment, ty)?;
                let size = self.types.size(ty)?.checked_div(*count).unwrap_or(0);
                let (bytes, addresses) = (data.bytes.len(), data.addresses.len());
                for index in 0..*count {
                    self.put_constant(element, environment, at + index * size, data, uses)?;
                    let is_zero = (data.bytes.len(), data.addresses.len()) == (bytes, addresses)
                        && data.bytes.last().is_none_or(|(start, last)| start + last.len() as u64 <= at);
                    if is_zero {
                        break;
                    }
                }
            }
            Constant::Function(id, arguments) => {
                let arguments = arguments.iter().map(|it| environment.get(*it as usize).copied().flatten());
                let number = self.need_function(*id, arguments.collect::<Option<_>>()?);
                uses.insert(Item::Function(number));
                data.addresses.push((at, format!("(ptr)F{number}")));
            }
            Constant::Table(index) => {
                let witness = environment.get(*index as usize).copied().flatten()?;
                self.need_table(witness);
                uses.insert(Item::Table(witness));
                let before = self.methods_before(witness);
                data.addresses.push((at, format!("(ptr)(W{} + {before})", witness.0)));
            }
            Constant::Static(id, 0) if let Some(function) = self.types.program.c_pointers.get(id) => {
                let (item, value) = self.c_pointer(*function).ok()?;
                uses.insert(item);
                data.addresses.push((at, value));
            }
            Constant::Static(id, offset) => {
                self.need_static(*id);
                uses.insert(Item::Static(*id));
                data.addresses.push((at, format!("(ptr)S{id} + {offset}ull")));
            }
        }
        Some(())
    }

    // ---- Files

    fn declare(&mut self, uses: &Uses, out: &mut String, in_data: bool) {
        for it in uses {
            let _ = match it {
                Item::Type(ty) => match self.types.layout(*ty) {
                    Some(it) => {
                        writeln!(out, "typedef struct {{ _Alignas({}) u8 b[{}]; }} T{};", it.align, it.size, ty.0)
                    }
                    None => Ok(()),
                },
                // Data has only the function's address.
                Item::Function(number) if in_data => writeln!(out, "void F{number}(void);"),
                Item::Function(number) => {
                    let written = self.functions[*number as usize].written.as_ref();
                    let signature = written.map_or_else(Signature::empty, |it| it.signature.clone());
                    writeln!(out, "{};", signature.declare(&format!("F{number}"), false))
                }
                Item::Static(id) => {
                    let is_writable = match self.types.program.statics.get(id) {
                        Some(it) => it.writable,
                        None => self.types.program.ids.name(*id) == INPUT_BOUNDS,
                    };
                    writeln!(out, "extern {}u8 S{id}[];", if is_writable { "" } else { "const " })
                }
                Item::ThreadLocal(id) => writeln!(out, "extern _Thread_local u8 L{id}[];"),
                Item::Table(witness) => writeln!(out, "extern const ptr W{}[];", witness.0),
                Item::Foreign(id) => {
                    let Some(Foreign::Symbol(symbol)) = self.types.program.foreign.get(id) else { continue };
                    writeln!(out, "void X{id}(void) __asm__(C_NAME(\"{symbol}\"));")
                }
                Item::Callback(id) => {
                    let crossing = self.types.program.crossings.get(id);
                    let label = match crossing.and_then(|it| it.symbol.as_ref()) {
                        Some(symbol) => format!(" __asm__(C_NAME(\"{symbol}\"))"),
                        None => String::new(),
                    };
                    writeln!(out, "void C{id}(void){label};")
                }
                Item::SystemCall(name, count) => {
                    let parameters = vec!["u64"; *count].join(", ");
                    let parameters = if *count == 0 { "void".into() } else { parameters };
                    writeln!(out, "u64 sys_{name}({parameters});")
                }
            };
        }
    }

    /// Writes the program that starts with the function `main` to C files in a folder.
    pub fn write(&mut self, main: Id, folder: &Path) -> std::io::Result<()> {
        let start = self.need_function(main, Vec::new());
        // C's code may call any export, and may start threads, whose locals have to be dropped.
        let calls_c = self.types.program.crossings.values().any(|it| it.role != Role::ThreadEnd);
        let mut thread_end = None;
        for (id, role, is_export) in
            self.types.program.clone().crossings.iter().map(|(id, it)| (*id, it.role, it.symbol.is_some()))
        {
            if role == Role::Entry && is_export && self.need_callback(id).is_err() {
                self.warn(format!("the export {} can't be called from C", self.types.program.name_of(id)));
            }
            if role == Role::ThreadEnd && calls_c {
                thread_end = Some(self.need_function(id, Vec::new()));
            }
        }
        let (statics, tables) = self.find_all();

        let mut entry = format!("u8 rt_program(void) {{ return F{start}(); }}\n");
        let mut entry_uses = Uses::from([Item::Function(start)]);
        let written = self.functions[start as usize].written.as_ref();
        let result = written.map_or(String::new(), |it| it.signature.result.clone());
        let types = written.into_iter().flat_map(|it| &it.uses).filter_map(|it| match it {
            Item::Type(ty) => Some(*ty),
            _ => None,
        });
        if let Some(ty) = types.into_iter().find(|it| format!("T{}", it.0) == result) {
            // An `ExitCode`, which holds a byte.
            let offset = self.types.field(ty, 0, 0).map_or(0, |it| it.offset);
            entry_uses.insert(Item::Type(ty));
            entry = format!("u8 rt_program(void) {{ {result} it = F{start}(); return it.b[{offset}]; }}\n");
        }
        match thread_end {
            Some(end) => {
                entry_uses.insert(Item::Function(end));
                let _ = writeln!(entry, "void (*const rt_thread_end)(void) = (void (*)(void))F{end};");
            }
            None => entry.push_str("void (*const rt_thread_end)(void) = 0;\n"),
        }
        let _ = writeln!(entry, "const u8 rt_calls_c = {};", calls_c as u8);
        for (name, count) in self.system_calls() {
            let parameters: Vec<String> = (0..count).map(|it| format!("u64 a{it}")).collect();
            let parameters = if count == 0 { "void".into() } else { parameters.join(", ") };
            let _ = writeln!(
                entry,
                "__attribute__((weak)) u64 sys_{name}({parameters}) {{ return rt_no_call(\"{name}\"); }}"
            );
        }
        if let Some(inputs) = self.statics.iter().find(|id| self.types.program.ids.name(**id) == INPUT_BOUNDS) {
            let _ = writeln!(entry, "ptr const rt_inputs = S{inputs};");
            entry_uses.insert(Item::Static(*inputs));
        } else {
            entry.push_str("ptr const rt_inputs = 0;\n");
        }
        let mut text = String::from("#include \"rt.h\"\n");
        self.declare(&entry_uses, &mut text, false);
        text.push_str(&entry);
        std::fs::write(folder.join("entry.c"), text)?;

        let mut text = String::from("#include \"rt.h\"\n");
        let uses = self.callbacks.values().flat_map(|it| it.1.iter().cloned()).collect();
        self.declare(&uses, &mut text, false);
        text.extend(self.callbacks.values().map(|it| it.0.as_str()));
        std::fs::write(folder.join("callbacks.c"), text)?;

        for (name, data) in [("statics", statics), ("tables", tables)] {
            let mut text = String::from("#include \"rt.h\"\n");
            self.declare(&data.uses, &mut text, true);
            if name == "statics" {
                for id in self.thread_locals.clone() {
                    self.define_thread_local(id, &mut text);
                }
            }
            text.push_str(&data.text);
            std::fs::write(folder.join(format!("{name}.c")), text)?;
        }

        let mut files = 0;
        let mut first = 0;
        while first < self.functions.len() {
            let mut last = first;
            let mut size = 0;
            while last < self.functions.len() && size < FILE_SIZE {
                size += self.text_of(last).len();
                last += 1;
            }
            files += 1;
            let text = self.function_file(first, last);
            std::fs::write(folder.join(format!("code{files:04}.c")), text)?;
            first = last;
        }

        let stubs: String = self
            .stubs
            .iter()
            .map(|id| format!("function_item (callee {} [])\n", self.types.program.ids.name(*id)))
            .collect();
        std::fs::write(folder.join("stubs"), stubs)?;
        for id in &self.stubs {
            let program = &self.types.program;
            let why = program.skipped.get(id).cloned().unwrap_or_else(|| {
                "it has no MIR, as of an `asm fn`, which is for x86-64".into()
            });
            eprintln!("mirc: not compiled: {}: {why}", program.name_of(*id));
        }
        for (text, count) in &self.warnings {
            eprintln!("mirc: {text} ({count} times)");
        }
        eprintln!(
            "mirc: {} functions, {} statics and {} tables, in {files} files",
            self.functions.len(),
            self.statics.len(),
            self.tables.len()
        );
        Ok(())
    }

    fn text_of(&self, number: usize) -> &str {
        self.functions[number].written.as_ref().map_or("", |it| &it.text)
    }

    fn system_calls(&self) -> BTreeMap<String, usize> {
        let mut calls = BTreeMap::new();
        for it in self.functions.iter().filter_map(|it| it.written.as_ref()) {
            for used in &it.uses {
                if let Item::SystemCall(name, count) = used {
                    calls.insert(name.clone(), *count);
                }
            }
        }
        calls
    }

    /// A file with these functions, and the short ones that they call.
    fn function_file(&mut self, first: usize, last: usize) -> String {
        let mut uses = Uses::new();
        let mut copied = BTreeSet::new();
        let mut waiting: Vec<usize> = (first..last).collect();
        let mut room = 4 * FILE_SIZE;
        while let Some(number) = waiting.pop() {
            let Some(written) = &self.functions[number].written else { continue };
            for it in &written.uses {
                if let Item::Function(callee) = it {
                    let callee = *callee as usize;
                    let size = self.text_of(callee).len();
                    let is_own = (first..last).contains(&callee);
                    if !is_own && size <= SHORT && size <= room && copied.insert(callee) {
                        room -= size;
                        waiting.push(callee);
                    }
                }
                uses.insert(it.clone());
            }
            uses.insert(Item::Function(number as u32));
        }
        let mut out = String::from("#include \"rt.h\"\n");
        self.declare(&uses, &mut out, false);
        for number in copied.into_iter().chain(first..last) {
            let Instance { id, arguments, written } = &self.functions[number];
            let Some(written) = written else { continue };
            let title = self.types.program.name_of(*id);
            let shown: Vec<String> = arguments.iter().map(|it| self.types.show(*it)).collect();
            let mut title = format!("{title}<{}>", shown.join(", ")).replace("*/", "* /");
            title.truncate(title.floor_char_boundary(200));
            let is_own = (first..last).contains(&number);
            let _ = write!(
                out,
                "\n/* {title} */\n{}{} {{ ",
                if is_own { "" } else { "COPY " },
                written.signature.declare(&format!("F{number}"), true)
            );
            out.push_str(&written.text);
            out.push_str("rt_unreachable(); }\n");
        }
        out
    }

    fn define_thread_local(&mut self, id: Id, out: &mut String) {
        let Some(it) = self.types.program.thread_locals.get(&id).cloned() else {
            let name = self.types.program.name_of(id);
            self.warn(format!("no thread-local {name}"));
            let _ = writeln!(out, "_Thread_local u8 L{id}[1];");
            return;
        };
        let mut environment = Environment::new();
        self.types.add_terms(&it.terms, &mut environment);
        let layout = self.types.type_in(&environment, &it.ty).and_then(|ty| self.types.layout(ty));
        let (size, align) = layout.map_or((1, 1), |it| (it.size.max(1), it.align));
        let _ = writeln!(out, "_Thread_local _Alignas({align}) u8 L{id}[{size}];");
    }
}

/// Defines a variable with these bytes and addresses, and zeros for the rest. Other data may have declared it as
/// an array of bytes, so in C the definition has a name of its own.
fn define_data(out: &mut String, name: &str, kind: &str, size: u64, align: u64, data: Data) {
    enum Part {
        Bytes(Vec<u8>),
        Address(String),
    }
    let mut parts: Vec<(u64, Part)> = Vec::new();
    parts.extend(data.bytes.into_iter().map(|(at, it)| (at, Part::Bytes(it))));
    parts.extend(data.addresses.into_iter().map(|(at, it)| (at, Part::Address(it))));
    if parts.is_empty() {
        let _ = writeln!(out, "{kind}_Alignas({align}) u8 {name}[{}] = {{ 0 }};", size.max(1));
        return;
    }
    parts.sort_by_key(|it| it.0);
    let (mut members, mut values) = (String::new(), String::new());
    let mut at = 0;
    for (index, (start, part)) in parts.iter().enumerate() {
        if *start > at {
            let _ = write!(members, " u8 z{index}[{}];", start - at);
        }
        match part {
            Part::Bytes(bytes) => {
                let _ = write!(members, " u8 m{index}[{}];", bytes.len());
                let _ = write!(values, ".m{index} = \"");
                for (position, byte) in bytes.iter().enumerate() {
                    match byte {
                        b'"' | b'\\' | b'?' => {
                            let _ = write!(values, "\\{}", *byte as char);
                        }
                        b' '..=b'~' => values.push(*byte as char),
                        _ => {
                            let _ = write!(values, "\\{byte:03o}");
                        }
                    }
                    if position % 4096 == 4095 {
                        values.push_str("\"\n\"");
                    }
                }
                values.push_str("\", ");
                at = start + bytes.len() as u64;
            }
            Part::Address(it) => {
                let _ = write!(members, " ptr m{index};");
                let _ = write!(values, ".m{index} = {it}, ");
                at = start + 8;
            }
        }
    }
    if at < size {
        let _ = write!(members, " u8 z[{}];", size - at);
    }
    let _ = writeln!(
        out,
        "{kind}_Alignas({align}) struct __attribute__((packed)) {{{members} }} D{name} __asm__(C_NAME(\"{name}\")) = {{ {values}}};"
    );
}

/// The owner of an id that has no item of its own, after `Prelude.antt`: `nested owner index` is
/// `(owner + 1) * 2^32 + index`. This follows it to an item, and says whether that is item 0, which
/// owns the built-in ones.
pub fn is_built_in(number: &str) -> bool {
    let mut limbs: Vec<u32> = Vec::new();
    for digit in number.bytes() {
        let mut carry = u64::from(digit - b'0');
        for limb in &mut limbs {
            let next = u64::from(*limb) * 10 + carry;
            *limb = next as u32;
            carry = next >> 32;
        }
        if carry > 0 {
            limbs.push(carry as u32);
        }
    }
    if limbs.len() < 2 {
        return false;
    }
    while limbs.len() >= 2 {
        limbs.remove(0);
        for limb in &mut limbs {
            let (next, borrows) = limb.overflowing_sub(1);
            *limb = next;
            if !borrows {
                break;
            }
        }
        while limbs.last() == Some(&0) {
            limbs.pop();
        }
    }
    limbs.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_items_are_nested_in_item_zero() {
        let nested = |owner: u128, index: u128| (owner + 1) * (1 << 32) + index;
        let tuple = nested(nested(0, 3), 2);
        for id in [nested(0, 0), tuple, nested(tuple, 77)] {
            assert!(is_built_in(&id.to_string()), "{id}");
        }
        for id in [0, 5, u32::MAX as u128, nested(7, 0), nested(nested(12, 1), 3)] {
            assert!(!is_built_in(&id.to_string()), "{id}");
        }
    }

    #[test]
    fn data_is_written_with_its_gaps() {
        let mut data = Data::default();
        data.put(0, &[1, 0]);
        data.put(2, b"a\"");
        data.put(16, &[0, 0]);
        data.addresses.push((8, "(ptr)F1".into()));
        let mut out = String::new();
        define_data(&mut out, "S1", "const ", 24, 8, data);
        let expected = "const _Alignas(8) struct __attribute__((packed)) { u8 m0[4]; u8 z1[4]; ptr m1; u8 z[8]; } \
                        DS1 __asm__(C_NAME(\"S1\")) = { .m0 = \"\\001\\000a\\\"\", .m1 = (ptr)F1, };\n";
        assert_eq!(out, expected);
    }
}
