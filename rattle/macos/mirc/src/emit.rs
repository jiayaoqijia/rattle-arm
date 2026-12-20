// SPDX-License-Identifier: GPL-3.0-only

//! Writes one function, with its generic arguments filled in, as C.
//!
//! Every local is a C local. A value of a struct, enum, array or vector type is a C struct that has
//! only its bytes, so that nothing here relies on how C lays out anything. Integers are unsigned in
//! C whatever their sign is, and an operator that goes by the sign casts. Where MIR's semantics has
//! no defined result (it faults), the C does something harmless or traps.

use crate::mir::*;
use crate::program::{Item, Whole};
use crate::types::*;
use std::collections::BTreeSet;
use std::fmt::Write;

/// There is no layout or value for something that the code needs, so it has to abort instead.
#[derive(Debug)]
pub struct TooDeep;

pub type Emitted<T> = Result<T, TooDeep>;

/// What a piece of C refers to.
pub type Uses = BTreeSet<Item>;

pub struct Writer<'w> {
    pub whole: &'w mut Whole,
    pub uses: Uses,
    /// The traits whose tables this function tells apart when it runs.
    pub dispatches: BTreeSet<Id>,
    out: String,
    environment: Environment,
    locals: Vec<Con>,
    /// The enclosing blocks and loops, with whether something jumps to each.
    labels: Vec<(u32, bool)>,
    /// The labels that a coroutine goes on from, until they are written.
    resumes_at: BTreeSet<u32>,
    next_name: u32,
    /// Whether an operand that is a vector stands for its lane `i`.
    in_lane: bool,
}

/// A function's C, without its name's declaration.
pub struct Written {
    pub text: String,
    pub signature: Signature,
    pub uses: Uses,
    pub dispatches: BTreeSet<Id>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signature {
    pub result: String,
    pub parameters: Vec<String>,
}

impl Signature {
    /// Of a function that aborts before it looks at any argument.
    pub fn empty() -> Signature {
        Signature { result: "void".into(), parameters: Vec::new() }
    }

    pub fn declare(&self, name: &str, with_names: bool) -> String {
        let mut out = format!("{} {name}(", self.result);
        for (index, ty) in self.parameters.iter().enumerate() {
            if index > 0 {
                out.push_str(", ");
            }
            out.push_str(ty);
            if with_names {
                let _ = write!(out, " v{index}");
            }
        }
        if self.parameters.is_empty() {
            out.push_str("void");
        }
        out.push(')');
        out
    }
}

fn unsigned(bits: u32) -> &'static str {
    match bits {
        8 => "u8",
        16 => "u16",
        32 => "u32",
        64 => "u64",
        _ => "u128",
    }
}

fn signed(bits: u32) -> &'static str {
    match bits {
        8 => "i8",
        16 => "i16",
        32 => "i32",
        64 => "i64",
        _ => "i128",
    }
}

/// An integer literal.
pub fn number(bits: u32, value: u128) -> String {
    let value = if bits < 128 { value & ((1 << bits) - 1) } else { value };
    if value >> 64 != 0 {
        format!("((u128){}ull << 64 | {}ull)", value >> 64, value as u64)
    } else if bits == 32 {
        format!("{value}u")
    } else if bits == 64 {
        format!("{value}ull")
    } else {
        format!("(({}){value}ull)", unsigned(bits))
    }
}

/// What kind of scalar an operator works on.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Bool,
    Int(IntTy),
    Float(u32),
    Pointer,
    Other,
}

impl Whole {
    /// The C type of a value.
    pub fn c_type(&mut self, ty: Con, uses: &mut Uses) -> Emitted<String> {
        Ok(match self.types.get(ty) {
            Concrete::Unit => "unit".into(),
            Concrete::Bool => "u8".into(),
            Concrete::Int(it) => unsigned(it.bits).into(),
            Concrete::Float(32) | Concrete::MaybeNan(32) => "f32".into(),
            Concrete::Float(_) | Concrete::MaybeNan(_) => "f64".into(),
            Concrete::RawPointer | Concrete::NonNull => "ptr".into(),
            Concrete::Const(_) | Concrete::Witness(..) => return Err(TooDeep),
            _ => {
                self.types.layout(ty).ok_or(TooDeep)?;
                uses.insert(Item::Type(ty));
                format!("T{}", ty.0)
            }
        })
    }

    fn kind(&self, ty: Con) -> Kind {
        match self.types.get(ty) {
            Concrete::Bool => Kind::Bool,
            Concrete::Int(it) => Kind::Int(*it),
            Concrete::Float(bits) | Concrete::MaybeNan(bits) => Kind::Float(*bits),
            Concrete::RawPointer | Concrete::NonNull => Kind::Pointer,
            _ => Kind::Other,
        }
    }

    /// An expression for the variant that memory at `at` holds, as a `u32`.
    pub fn variant_number(&mut self, ty: Con, at: &str) -> Emitted<String> {
        let shape = self.types.shape(ty).ok_or(TooDeep)?;
        let untagged = shape.untagged.unwrap_or(0);
        let size = shape.tag.size as u32;
        let tagged: Vec<(u64, u64)> =
            shape.tags.iter().enumerate().filter_map(|(index, tag)| Some((index as u64, (*tag)?))).collect();
        if size == 0 || tagged.is_empty() {
            return Ok(format!("{untagged}u"));
        }
        let bits = 8 * size;
        let word = unsigned(bits);
        let load = format!("load_{word}({at} + {})", shape.tag.start);
        let mask = u64::MAX >> (64 - bits);
        let (lowest, first) = tagged[0];
        let is_run = tagged.iter().all(|(index, tag)| *tag == first.wrapping_add(index - lowest) & mask);
        if !is_run {
            let mut out = format!("({{ {word} n_ = {load}; ");
            for (index, tag) in &tagged {
                let _ = write!(out, "n_ == {} ? {index}u : ", number(bits, *tag as u128));
            }
            let _ = write!(out, "{untagged}u; }})");
            return Ok(out);
        }
        let moved = match first {
            0 => load,
            _ => format!("({word})({load} - {})", number(bits, first as u128)),
        };
        let plus = if lowest == 0 { String::new() } else { format!(" + {lowest}u") };
        if shape.untagged.is_none() {
            return Ok(format!("(u32)({moved}{plus})"));
        }
        let span = tagged[tagged.len() - 1].0 - lowest;
        Ok(format!("({{ {word} n_ = {moved}; n_ <= {} ? (u32)(n_{plus}) : {untagged}u; }})", number(bits, span as u128)))
    }

    pub fn literal(&mut self, ty: Con, bits: u128, uses: &mut Uses) -> Emitted<String> {
        Ok(match self.types.get(ty) {
            Concrete::Unit => "(unit){}".into(),
            Concrete::Bool => format!("((u8){bits})"),
            Concrete::Int(it) => number(it.bits, bits),
            Concrete::Float(32) | Concrete::MaybeNan(32) => format!("f32_from({}u)", bits as u32),
            Concrete::Float(_) | Concrete::MaybeNan(_) => format!("f64_from({}ull)", bits as u64),
            Concrete::RawPointer | Concrete::NonNull => format!("((ptr){}ull)", bits as u64),
            _ => {
                let name = self.c_type(ty, uses)?;
                format!("({{ {name} u_; u_; }})")
            }
        })
    }
}

/// How C passes a value.
#[derive(Clone, PartialEq, Debug)]
enum Passed {
    Plain,
    /// A slice parameter is two of C's: its address and its length.
    Slice,
    /// The value's bytes are those of another C type. A struct of up to four floats goes in registers for
    /// floats. Apple's convention extends a small integer by its sign, so C has to know that it has one.
    As(String),
}

/// The system's variadic functions, with how many parameters come before the `...`. An import lists the types
/// of all arguments, and Apple's convention passes those after the others on the stack.
const VARIADIC: [(&str, usize); 28] = [
    ("asprintf", 2),
    ("dprintf", 2),
    ("err", 2),
    ("errx", 2),
    ("execl", 2),
    ("execle", 2),
    ("execlp", 2),
    ("fcntl", 2),
    ("fprintf", 2),
    ("fscanf", 2),
    ("fwprintf", 2),
    ("ioctl", 2),
    ("open", 2),
    ("openat", 3),
    ("printf", 1),
    ("scanf", 1),
    ("sem_open", 2),
    ("semctl", 3),
    ("shm_open", 2),
    ("snprintf", 3),
    ("sprintf", 2),
    ("sscanf", 2),
    ("swprintf", 3),
    ("syscall", 1),
    ("syslog", 2),
    ("ulimit", 1),
    ("warn", 1),
    ("warnx", 1),
];

const SLICES: [&str; 3] = ["core::slice::RefSlice", "core::slice::MutSlice", "core::str::RefStr"];

impl Whole {
    fn passed(&mut self, ty: Con, is_parameter: bool) -> Passed {
        if let Concrete::Instance(id, _) = self.types.get(ty)
            && is_parameter
            && self.types.program.paths.get(id).is_some_and(|it| SLICES.contains(&it.as_str()))
        {
            return Passed::Slice;
        }
        let size = self.types.layout(ty).map_or(0, |it| it.size);
        let integer = |it: IntTy| format!("{}{}", if it.signed { 'i' } else { 'u' }, it.bits);
        match *self.types.get(ty) {
            Concrete::Int(it) if it.signed => return Passed::As(integer(it)),
            Concrete::Float(_) | Concrete::MaybeNan(_) => return Passed::Plain,
            Concrete::Instance(id, _) => {
                let definition = self.types.program.types.get(&id);
                if let Some(tag) = definition.and_then(|it| it.repr.tag)
                    && u64::from(tag.bits) == 8 * size
                {
                    return Passed::As(integer(tag));
                }
            }
            _ => {}
        }
        let mut floats = Vec::new();
        if size == 0 || size > 32 || !self.add_floats(ty, 0, &mut floats) {
            return Passed::Plain;
        }
        floats.sort_unstable();
        floats.dedup();
        let bits = floats.first().map_or(0, |it| it.1);
        let is_packed = |(index, it): (usize, &(u64, u32))| *it == (index as u64 * u64::from(bits / 8), bits);
        if size == floats.len() as u64 * u64::from(bits / 8) && floats.iter().enumerate().all(is_packed) && floats.len() <= 4 {
            Passed::As(format!("floats{bits}_{}", floats.len()))
        } else {
            Passed::Plain
        }
    }

    /// Adds the offset and the size of each float in a value, and gives whether it holds nothing else.
    fn add_floats(&mut self, ty: Con, offset: u64, out: &mut Vec<(u64, u32)>) -> bool {
        if self.types.layout(ty).is_some_and(|it| it.size == 0) {
            return true;
        }
        match *self.types.get(ty) {
            Concrete::Float(bits) | Concrete::MaybeNan(bits) => {
                out.push((offset, bits));
                true
            }
            Concrete::MaybeUninit(inner) => self.add_floats(inner, offset, out),
            Concrete::Array(element, count) if count <= 4 => {
                let size = self.types.layout(element).map_or(0, |it| it.size);
                (0..count).all(|index| self.add_floats(element, offset + index * size, out))
            }
            Concrete::Instance(..) => {
                if self.types.shape(ty).is_none_or(|it| it.tags.len() != 1 || it.tag.size > 0) {
                    return false;
                }
                let mut index = 0;
                while let Some(field) = self.types.field(ty, 0, index) {
                    if !self.add_floats(field.ty, offset + field.offset, out) {
                        return false;
                    }
                    index += 1;
                }
                true
            }
            _ => false,
        }
    }

    /// What C calls for an `extern "C" fn`, which may be its own code.
    pub fn c_pointer(&mut self, id: Id) -> Emitted<(Item, String)> {
        if let Some(it) = self.types.program.crossings.get(&id)
            && it.role == Role::Import
        {
            return Ok((Item::Foreign(it.adapter), format!("(ptr)X{}", it.adapter)));
        }
        self.need_callback(id)?;
        Ok((Item::Callback(id), format!("(ptr)C{id}")))
    }

    /// The C function that other languages call to run this one. It is written once.
    pub fn need_callback(&mut self, id: Id) -> Emitted<()> {
        if self.callbacks.contains_key(&id) {
            return Ok(());
        }
        let it = self.types.program.functions.get(&id).ok_or(TooDeep)?.clone();
        let environment = self.types.instantiate(&it.generics, &[]).ok_or(TooDeep)?;
        let mut uses = Uses::new();
        let (mut parameters, mut arguments) = (Vec::new(), Vec::new());
        for (index, ty) in it.parameters.iter().enumerate() {
            let ty = self.types.type_in(&environment, ty).ok_or(TooDeep)?;
            let name = self.c_type(ty, &mut uses)?;
            match self.passed(ty, true) {
                _ if self.types.layout(ty).is_some_and(|it| it.size == 0) => arguments.push(format!("({name}){{}}")),
                Passed::Slice => {
                    // C may pass null for an empty one.
                    parameters.push(format!("ptr a{index}, u64 l{index}"));
                    arguments.push(format!(
                        "({{ struct {{ ptr a; u64 l; }} s_ = {{ a{index} ? a{index} : (ptr)4096ull, l{index} }}; *({name}*)&s_; }})"
                    ));
                }
                Passed::As(other) => {
                    parameters.push(format!("{other} a{index}"));
                    arguments.push(format!("*({name}*)&a{index}"));
                }
                Passed::Plain => {
                    let mask = if self.kind(ty) == Kind::Bool { " & 1" } else { "" };
                    parameters.push(format!("{name} a{index}"));
                    arguments.push(format!("a{index}{mask}"));
                }
            }
        }
        let ty = self.types.type_in(&environment, &it.result).ok_or(TooDeep)?;
        let name = self.c_type(ty, &mut uses)?;
        let number = self.need_function(id, Vec::new());
        uses.insert(Item::Function(number));
        let call = format!("F{number}({})", arguments.join(", "));
        let parameters = if parameters.is_empty() { "void".into() } else { parameters.join(", ") };
        // An export has a name that C knows.
        let text = match self.passed(ty, false) {
            _ if self.types.layout(ty).is_some_and(|it| it.size == 0) => {
                format!("void C{id}({parameters}) {{ rt_enter(); {call}; }}\n")
            }
            Passed::As(returned) => {
                format!("{returned} C{id}({parameters}) {{ rt_enter(); {name} r_ = {call}; return *({returned}*)&r_; }}\n")
            }
            _ => format!("{name} C{id}({parameters}) {{ rt_enter(); return {call}; }}\n"),
        };
        let symbol = self.types.program.crossings.get(&id).and_then(|it| it.symbol.clone());
        let text = match (symbol, text.split_once(" {")) {
            (Some(symbol), Some((header, _))) => {
                format!("__attribute__((used, visibility(\"default\"))) {header} __asm__(C_NAME(\"{symbol}\"));\n{text}")
            }
            _ => text,
        };
        self.callbacks.insert(id, (text, uses));
        Ok(())
    }
}

/// Adds the labels that a coroutine can go on from, which aren't inside a `with_storage`.
fn add_labels(body: &Body, out: &mut BTreeSet<u32>) {
    for it in body {
        match it {
            Statement::Label(number) => drop(out.insert(*number)),
            Statement::Block(body) | Statement::Loop(body) => add_labels(body, out),
            Statement::Cond(_, yes, no) => {
                add_labels(yes, out);
                add_labels(no, out);
            }
            Statement::Switch(_, arms, otherwise) => {
                arms.iter().for_each(|it| add_labels(&it.1, out));
                add_labels(otherwise, out);
            }
            _ => {}
        }
    }
}

/// Writes a function's body. It fails if the function has to abort as it starts.
pub fn function(whole: &mut Whole, id: Id, arguments: &[Con]) -> Emitted<Written> {
    let it = whole.types.program.functions.get(&id).ok_or(TooDeep)?.clone();
    let environment = whole.types.instantiate(&it.generics, arguments).ok_or(TooDeep)?;
    if environment.iter().any(Option::is_none) {
        return Err(TooDeep);
    }
    let mut writer = Writer {
        whole,
        uses: Uses::new(),
        dispatches: BTreeSet::new(),
        out: String::new(),
        environment,
        locals: Vec::new(),
        labels: Vec::new(),
        resumes_at: BTreeSet::new(),
        next_name: 0,
        in_lane: false,
    };
    let mut parameters = Vec::new();
    for ty in &it.parameters {
        parameters.push(writer.add_local(ty)?);
    }
    for ty in &it.variables {
        let name = writer.add_local(ty)?;
        let _ = write!(writer.out, "{name} v{}; ", writer.locals.len() - 1);
    }
    writer.out.push('\n');
    let result = writer.ty(&it.result)?;
    let result = writer.c_type(result)?;
    if let Some(resume) = &it.resumes {
        writer.resume(resume, &it.body)?;
    }
    writer.body(&it.body);
    // Those in a statement that isn't written.
    for number in std::mem::take(&mut writer.resumes_at) {
        let _ = writeln!(writer.out, "rt_unreachable(); R{number}: rt_abort(TYPE_OVERFLOW);");
    }
    Ok(Written {
        text: writer.out,
        signature: Signature { result, parameters },
        uses: writer.uses,
        dispatches: writer.dispatches,
    })
}

impl Writer<'_> {
    fn c_type(&mut self, ty: Con) -> Emitted<String> {
        self.whole.c_type(ty, &mut self.uses)
    }

    fn ty(&mut self, ty: &Ty) -> Emitted<Con> {
        self.whole.types.type_in(&self.environment, ty).ok_or(TooDeep)
    }

    fn size(&mut self, ty: Con) -> Emitted<u64> {
        self.whole.types.size(ty).ok_or(TooDeep)
    }

    fn add_local(&mut self, ty: &Ty) -> Emitted<String> {
        let ty = self.ty(ty)?;
        let name = self.c_type(ty)?;
        self.locals.push(ty);
        Ok(name)
    }

    fn generic(&self, index: Index) -> Emitted<Con> {
        self.environment.get(index as usize).copied().flatten().ok_or(TooDeep)
    }

    fn fresh(&mut self) -> u32 {
        self.next_name += 1;
        self.next_name
    }

    // ---- Operands and places

    /// An operand's C and its type.
    fn operand(&mut self, it: &Operand) -> Emitted<(String, Con)> {
        match it {
            Operand::Copy(local) => {
                let ty = self.locals[*local as usize];
                if self.in_lane
                    && let Concrete::Simd(lane, _) = *self.whole.types.get(ty)
                {
                    let name = self.c_type(lane)?;
                    return Ok((format!("(({name}*)v{local}.b)[i]"), lane));
                }
                Ok((format!("v{local}"), ty))
            }
            Operand::Constant(ty, bits) => {
                let ty = self.ty(ty)?;
                Ok((self.whole.literal(ty, *bits, &mut self.uses)?, ty))
            }
        }
    }

    fn value(&mut self, it: &Operand) -> Emitted<String> {
        Ok(self.operand(it)?.0)
    }

    /// An operand as a `u64`, with its sign.
    fn word(&mut self, it: &Operand) -> Emitted<String> {
        let (value, ty) = self.operand(it)?;
        Ok(match self.whole.kind(ty) {
            Kind::Int(it) if it.signed && it.bits < 64 => format!("(u64)(i64)({})({value})", signed(it.bits)),
            Kind::Int(_) | Kind::Bool | Kind::Pointer => format!("(u64)({value})"),
            _ => return Err(TooDeep),
        })
    }

    /// A place's address, its type, and whether it may be at any address.
    fn place(&mut self, it: &Place) -> Emitted<(String, Con, bool)> {
        Ok(match it {
            Place::Deref(pointer, ty) => {
                let pointer = self.value(pointer)?;
                (pointer, self.ty(ty)?, false)
            }
            Place::Field(of, variant, index) => {
                let (at, ty, any) = self.place(of)?;
                let field = self.whole.types.field(ty, *variant, *index).ok_or(TooDeep)?;
                (if field.offset == 0 { at } else { format!("({at} + {}ull)", field.offset) }, field.ty, any)
            }
            Place::Element(of, index) => {
                let (at, ty, any) = self.place(of)?;
                let (Concrete::Array(element, _) | Concrete::Simd(element, _)) = *self.whole.types.get(ty) else {
                    return Err(TooDeep);
                };
                let size = self.size(element)?;
                (format!("({at} + {} * {size}ull)", self.word(index)?), element, any)
            }
            Place::Further(of, count) => {
                let (at, ty, any) = self.place(of)?;
                let size = self.size(ty)?;
                (format!("({at} + {} * {size}ull)", self.word(count)?), ty, any)
            }
            Place::Unaligned(of) => {
                let (at, ty, _) = self.place(of)?;
                (at, ty, true)
            }
        })
    }

    fn load_from(&mut self, at: &str, ty: Con, any: bool) -> Emitted<String> {
        if self.size(ty)? == 0 {
            return Ok(self.nothing(ty)?);
        }
        let name = self.c_type(ty)?;
        Ok(if any {
            format!("({{ {name} u_; __builtin_memcpy(&u_, {at}, sizeof u_); u_; }})")
        } else {
            format!("*({name}*)({at})")
        })
    }

    /// The one value of a type of size 0.
    fn nothing(&mut self, ty: Con) -> Emitted<String> {
        let name = self.c_type(ty)?;
        Ok(format!("({name}){{}}"))
    }

    // ---- Tables

    /// A witness that is known now, or else the address of a table.
    fn witness(&mut self, it: &GenericArg) -> Emitted<std::result::Result<Con, String>> {
        Ok(match it {
            GenericArg::Known(index) => Ok(self.generic(*index)?),
            GenericArg::FromTable(pointer) => Err(self.value(pointer)?),
            GenericArg::TablePart(pointer, index) => {
                Err(format!("((ptr*){})[{}]", self.value(pointer)?, index + 1))
            }
        })
    }

    fn table(&mut self, witness: Con) -> String {
        self.whole.need_table(witness);
        self.uses.insert(Item::Table(witness));
        format!("((ptr)(W{} + {}))", witness.0, self.whole.methods_before(witness))
    }

    fn known(&self, arguments: &[GenericArg]) -> Emitted<Vec<Con>> {
        let known = |it: &GenericArg| match it {
            GenericArg::Known(index) => self.generic(*index),
            _ => Err(TooDeep),
        };
        arguments.iter().map(known).collect()
    }

    fn function_name(&mut self, id: Id, arguments: Vec<Con>) -> String {
        let number = self.whole.need_function(id, arguments);
        self.uses.insert(Item::Function(number));
        format!("F{number}")
    }

    fn c_pointer(&mut self, id: Id) -> Emitted<String> {
        let (item, value) = self.whole.c_pointer(id)?;
        self.uses.insert(item);
        Ok(format!("({value})"))
    }

    fn foreign_name(&mut self, id: Id) -> String {
        self.uses.insert(Item::Foreign(id));
        format!("X{id}")
    }

    /// Calls a function as C does.
    fn foreign_call(
        &mut self,
        local: Local,
        callee: &str,
        symbol: Option<&str>,
        arguments: &[Operand],
    ) -> Emitted<()> {
        let (mut before, mut types, mut values) = (String::new(), Vec::new(), Vec::new());
        for (index, it) in arguments.iter().enumerate() {
            let (value, ty) = self.operand(it)?;
            let name = self.c_type(ty)?;
            if self.size(ty)? == 0 {
                continue;
            }
            let passed = self.whole.passed(ty, true);
            if passed == Passed::Plain {
                types.push(name);
                values.push(value);
                continue;
            }
            let _ = write!(before, "{name} a{index}_ = {value}; ");
            if let Passed::As(other) = passed {
                values.push(format!("*({other}*)&a{index}_"));
                types.push(other);
            } else {
                types.extend(["ptr".into(), "u64".into()]);
                values.extend([format!("*(ptr*)&a{index}_"), format!("((u64*)&a{index}_)[1]")]);
            }
        }
        if let Some((_, fixed)) = VARIADIC.iter().find(|it| Some(it.0) == symbol)
            && types.len() >= *fixed
        {
            types.truncate(*fixed);
            types.push("...".into());
        }
        let types = if types.is_empty() { "void".into() } else { types.join(", ") };
        let call = |result: &str| format!("(({result} (*)({types})){callee})({})", values.join(", "));

        let ty = self.locals[local as usize];
        let result = self.c_type(ty)?;
        let _ = match self.whole.passed(ty, false) {
            _ if self.size(ty)? == 0 => writeln!(self.out, "{{ {before}{}; }}", call("void")),
            Passed::As(returned) => {
                writeln!(self.out, "{{ {before}{returned} r_ = {}; v{local} = *({result}*)&r_; }}", call(&returned))
            }
            // Other languages may leave stray bits in one.
            _ if self.whole.kind(ty) == Kind::Bool => {
                writeln!(self.out, "{{ {before}v{local} = {} & 1; }}", call(&result))
            }
            _ => writeln!(self.out, "{{ {before}v{local} = {}; }}", call(&result)),
        };
        Ok(())
    }

    /// The function's name, if it is known now, or else an expression for its address.
    fn callee(&mut self, it: &FunctionRef) -> Emitted<Callee> {
        Ok(match it {
            FunctionRef::Function(id, arguments) => {
                let arguments = self.known(arguments)?;
                Callee::Known(self.function_name(*id, arguments))
            }
            FunctionRef::Method(witness, of_trait, index, more) => {
                let more = self.known(more)?;
                match self.witness(witness)? {
                    Ok(witness) => {
                        let (id, arguments) =
                            self.whole.types.method_of(witness, *index, &more).ok_or(TooDeep)?;
                        Callee::Known(self.function_name(id, arguments))
                    }
                    Err(table) if more.is_empty() => {
                        Callee::Address(format!("((ptr*){table})[-{}]", index + 1))
                    }
                    Err(table) => {
                        // A method of its own generic parameters isn't in the table, so this tells all
                        // of the program's tables of that trait apart.
                        self.dispatches.insert(*of_trait);
                        let mut out = format!("({{ ptr t_ = {table}; ");
                        for witness in self.whole.tables_of(*of_trait) {
                            let Some((id, arguments)) = self.whole.types.method_of(witness, *index, &more)
                            else {
                                continue;
                            };
                            let name = self.function_name(id, arguments);
                            let _ = write!(out, "t_ == {} ? (ptr){name} : ", self.table(witness));
                        }
                        out.push_str("(ptr)rt_no_method; })");
                        Callee::Address(out)
                    }
                }
            }
            FunctionRef::Indirect(pointer) | FunctionRef::IndirectC(pointer) => {
                Callee::Address(self.value(pointer)?)
            }
        })
    }

    // ---- Operators

    fn unary(&mut self, op: UnaryOp, ty: Con, a: &str) -> Emitted<String> {
        let kind = self.whole.kind(ty);
        Ok(match (op, kind) {
            (UnaryOp::Not, Kind::Bool) => format!("((u8)!{a})"),
            (UnaryOp::Not, Kind::Int(it)) => format!("(({})~{a})", unsigned(it.bits)),
            (UnaryOp::Neg, Kind::Int(it)) => format!("(({})(0 - {a}))", unsigned(it.bits)),
            (UnaryOp::Neg, Kind::Float(_)) => format!("(-{a})"),
            (UnaryOp::Abs(mode), Kind::Int(it)) => {
                let mode = if mode == Mode::Saturating { "saturating" } else { "wrapping" };
                format!("{}_abs_{mode}({a})", signed(it.bits))
            }
            (UnaryOp::Abs(_), Kind::Float(bits)) => format!("f{bits}_abs({a})"),
            (UnaryOp::LeadingZeros, Kind::Int(it)) => format!("{}_leading_zeros({a})", unsigned(it.bits)),
            (UnaryOp::TrailingZeros, Kind::Int(it)) => format!("{}_trailing_zeros({a})", unsigned(it.bits)),
            (UnaryOp::CountOnes, Kind::Int(it)) => format!("{}_count_ones({a})", unsigned(it.bits)),
            (UnaryOp::SwapBytes, Kind::Int(it)) => format!("{}_swap_bytes({a})", unsigned(it.bits)),
            (UnaryOp::ReverseBits, Kind::Int(it)) => format!("{}_reverse_bits({a})", unsigned(it.bits)),
            (UnaryOp::IsNan, Kind::Float(bits)) => format!("f{bits}_is_nan({a})"),
            (UnaryOp::Canonical, Kind::Float(bits)) => format!("f{bits}_canonical({a})"),
            (UnaryOp::Sqrt, Kind::Float(bits)) => format!("f{bits}_sqrt({a})"),
            (UnaryOp::ToWhole(rounding), Kind::Float(bits)) => {
                let name = match rounding {
                    Rounding::TowardZero => "trunc",
                    Rounding::TowardNegative => "floor",
                    Rounding::TowardPositive => "ceil",
                    Rounding::TiesAway => "round",
                    Rounding::TiesEven => "round_even",
                };
                format!("f{bits}_{name}({a})")
            }
            _ => return self.unsupported(&format!("{op:?} of {}", self.whole.types.show(ty))),
        })
    }

    fn unsupported<T>(&mut self, what: &str) -> Emitted<T> {
        self.whole.warn(format!("unsupported: {what}"));
        Err(TooDeep)
    }

    /// `b`'s type matters only for the amount of a shift.
    fn binary(&mut self, op: BinaryOp, ty: Con, a: &str, b: &str) -> Emitted<String> {
        use BinaryOp::*;
        let kind = self.whole.kind(ty);
        let compare = |sign: &str| match kind {
            Kind::Int(it) if it.signed => {
                let s = signed(it.bits);
                format!("((u8)(({s}){a} {sign} ({s}){b}))")
            }
            Kind::Pointer => format!("((u8)((u64){a} {sign} (u64){b}))"),
            _ => format!("((u8)({a} {sign} {b}))"),
        };
        match op {
            Eq => return Ok(compare("==")),
            Ne => return Ok(compare("!=")),
            Lt => return Ok(compare("<")),
            Le => return Ok(compare("<=")),
            Gt => return Ok(compare(">")),
            Ge => return Ok(compare(">=")),
            ThreeWay => return Ok(format!("((u8)({} - {}))", compare(">"), compare("<"))),
            _ => {}
        }
        Ok(match kind {
            Kind::Float(bits) => match op {
                Add(_) => format!("({a} + {b})"),
                Sub(_) => format!("({a} - {b})"),
                Mul(_) => format!("({a} * {b})"),
                Div(_) => format!("({a} / {b})"),
                Rem(_) => format!("f{bits}_rem({a}, {b})"),
                Min => format!("f{bits}_min({a}, {b})"),
                Max => format!("f{bits}_max({a}, {b})"),
                Minimum => format!("f{bits}_minimum({a}, {b})"),
                Maximum => format!("f{bits}_maximum({a}, {b})"),
                CopySign => format!("f{bits}_copy_sign({a}, {b})"),
                _ => return self.unsupported(&format!("{op:?} of floats")),
            },
            Kind::Bool => match op {
                BitAnd => format!("((u8)({a} & {b}))"),
                BitOr => format!("((u8)({a} | {b}))"),
                BitXor => format!("((u8)({a} ^ {b}))"),
                BitNand => format!("((u8)!({a} & {b}))"),
                Min => format!("((u8)({a} & {b}))"),
                Max => format!("((u8)({a} | {b}))"),
                _ => return self.unsupported(&format!("{op:?} of booleans")),
            },
            Kind::Int(it) => {
                let bits = it.bits;
                let (u, s) = (unsigned(bits), signed(bits));
                let own = if it.signed { s } else { u };
                // C would widen a narrower one to a signed `int`.
                let wide = if bits < 32 { "u32" } else { u };
                let amount = format!("((u32){b} & {})", bits - 1);
                match op {
                    Add(Mode::Saturating) => format!("(({u}){own}_add_saturating({a}, {b}))"),
                    Sub(Mode::Saturating) => format!("(({u}){own}_sub_saturating({a}, {b}))"),
                    Mul(Mode::Saturating) => format!("(({u}){own}_mul_saturating({a}, {b}))"),
                    Add(_) => format!("(({u})(({wide}){a} + ({wide}){b}))"),
                    Sub(_) => format!("(({u})(({wide}){a} - ({wide}){b}))"),
                    Mul(_) => format!("(({u})(({wide}){a} * ({wide}){b}))"),
                    Div(Mode::Strict) => format!("(({u})(({own}){a} / ({own}){b}))"),
                    Div(Mode::Saturating) => format!("(({u}){own}_div_saturating({a}, {b}))"),
                    Div(_) => format!("(({u}){own}_div_wrapping({a}, {b}))"),
                    Rem(Mode::Strict) => format!("(({u})(({own}){a} % ({own}){b}))"),
                    Rem(_) => format!("(({u}){own}_rem_wrapping({a}, {b}))"),
                    Min | Minimum => format!("(({u}){own}_min({a}, {b}))"),
                    Max | Maximum => format!("(({u}){own}_max({a}, {b}))"),
                    BitAnd => format!("(({u})({a} & {b}))"),
                    BitOr => format!("(({u})({a} | {b}))"),
                    BitXor => format!("(({u})({a} ^ {b}))"),
                    BitNand => format!("(({u})~({a} & {b}))"),
                    Shl(_) => format!("(({u})(({wide}){a} << {amount}))"),
                    Shr(_) => format!("(({u})(({own}){a} >> {amount}))"),
                    RotateLeft => format!("{u}_rotate_left({a}, {amount})"),
                    RotateRight => format!("{u}_rotate_right({a}, {amount})"),
                    BitDeposit => format!("{u}_bit_deposit({a}, {b})"),
                    BitExtract => format!("{u}_bit_extract({a}, {b})"),
                    CarrylessMul => format!("{u}_carryless_mul({a}, {b})"),
                    _ => return self.unsupported(&format!("{op:?} of integers")),
                }
            }
            Kind::Pointer | Kind::Other => {
                return self.unsupported(&format!("{op:?} of {}", self.whole.types.show(ty)));
            }
        })
    }

    fn cast(&mut self, kind: CastKind, from: Con, to: Con, a: &str) -> Emitted<String> {
        let (old, new) = (self.whole.kind(from), self.whole.kind(to));
        Ok(match (old, new) {
            (Kind::Pointer, Kind::Pointer) | (Kind::Bool, Kind::Bool) => a.to_owned(),
            (Kind::Pointer, Kind::Int(to)) => format!("(({})(u64){a})", unsigned(to.bits)),
            (Kind::Int(_), Kind::Pointer) => format!("((ptr)(u64){a})"),
            (Kind::Bool, Kind::Int(to)) => format!("(({}){a})", unsigned(to.bits)),
            (Kind::Int(_), Kind::Bool) => format!("((u8){a})"),
            (Kind::Int(from), Kind::Int(to)) if kind == CastKind::Saturating => self.clamped(from, to, a),
            (Kind::Int(from), Kind::Int(to)) => {
                let widened = if from.signed && from.bits < to.bits {
                    format!("({}){a}", signed(from.bits))
                } else {
                    a.to_owned()
                };
                format!("(({}){widened})", unsigned(to.bits))
            }
            (Kind::Float(32), Kind::Int(_)) if kind == CastKind::Bits => format!("f32_bits({a})"),
            (Kind::Float(_), Kind::Int(_)) if kind == CastKind::Bits => format!("f64_bits({a})"),
            (Kind::Int(_), Kind::Float(32)) if kind == CastKind::Bits => format!("f32_from({a})"),
            (Kind::Int(_), Kind::Float(_)) if kind == CastKind::Bits => format!("f64_from({a})"),
            (Kind::Float(from), Kind::Int(to)) => {
                let own = if to.signed { signed(to.bits) } else { unsigned(to.bits) };
                format!("(({})f{from}_to_{own}({a}))", unsigned(to.bits))
            }
            (Kind::Int(from), Kind::Float(to)) => {
                let own = if from.signed { signed(from.bits) } else { unsigned(from.bits) };
                format!("((f{to})({own}){a})")
            }
            (Kind::Bool, Kind::Float(to)) => format!("((f{to}){a})"),
            (Kind::Float(_), Kind::Float(to)) => format!("((f{to}){a})"),
            _ => {
                let text = format!("a cast of {} to {}", self.whole.types.show(from), self.whole.types.show(to));
                return self.unsupported(&text);
            }
        })
    }

    /// The nearest value of another integer type.
    fn clamped(&self, from: IntTy, to: IntTy, a: &str) -> String {
        let (old, new) = (unsigned(from.bits), unsigned(to.bits));
        let most = number(from.bits, to.max());
        let fits_above = to.max() >= from.max();
        if !from.signed {
            let within = format!("(({new}){a})");
            return match fits_above {
                true => within,
                false => format!("({{ {old} n_ = {a}; n_ > {most} ? ({new}){} : ({new})n_; }})", number(to.bits, to.max())),
            };
        }
        let s = signed(from.bits);
        let (least_is_fine, least) = match to.signed {
            true if to.bits >= from.bits => (true, String::new()),
            true => (false, format!("({s})(-1 - ({s}){most})")),
            false => (false, format!("({s})0")),
        };
        let mut out = format!("({{ {s} n_ = ({s}){a}; ");
        if !least_is_fine {
            let _ = write!(out, "n_ < {least} ? ({new}){least} : ");
        }
        if !fits_above {
            let _ = write!(out, "n_ > ({s}){most} ? ({new})({s}){most} : ");
        }
        let _ = write!(out, "({new})n_; }})");
        out
    }

    // ---- Expressions

    fn construct(&mut self, ty: Con, variant: u32, fields: &[Operand]) -> Emitted<String> {
        if *self.whole.types.get(ty) == Concrete::Unit {
            return Ok("(unit){}".into());
        }
        let name = self.c_type(ty)?;
        if self.size(ty)? == 0 {
            return self.nothing(ty);
        }
        let mut out = format!("({{ {name} t_;");
        for (index, operand) in fields.iter().enumerate() {
            let field = self.whole.types.field(ty, variant, index as u32).ok_or(TooDeep)?;
            let value = self.value(operand)?;
            if self.size(field.ty)? > 0 {
                let own = self.c_type(field.ty)?;
                let _ = write!(out, " *({own}*)(t_.b + {}) = {value};", field.offset);
            }
        }
        if matches!(self.whole.types.get(ty), Concrete::Instance(..)) {
            let shape = self.whole.types.shape(ty).ok_or(TooDeep)?;
            if let Some(Some(tag)) = shape.tags.get(variant as usize) {
                let bits = shape.tag.size as u32 * 8;
                let word = unsigned(bits);
                let _ = write!(out, " *({word}*)(t_.b + {}) = {};", shape.tag.start, number(bits, *tag as u128));
            }
        }
        out.push_str(" t_; })");
        Ok(out)
    }

    /// The address of an operand's bytes, for a type that is a struct in C.
    fn bytes_of(&mut self, it: &Operand) -> Emitted<(String, Con)> {
        let (value, ty) = self.operand(it)?;
        Ok(match it {
            Operand::Copy(_) => (format!("{value}.b"), ty),
            Operand::Constant(..) => {
                let name = self.c_type(ty)?;
                (format!("(({name}[1]){{ {value} }})->b"), ty)
            }
        })
    }

    fn size_from(&mut self, it: &GenericArg, part: usize) -> Emitted<String> {
        match self.witness(it)? {
            Ok(ty) => {
                let layout = self.whole.types.layout(ty).ok_or(TooDeep)?;
                Ok(format!("{}ull", [layout.size, layout.align][part]))
            }
            Err(descriptor) => Ok(format!("((u64*){descriptor})[{part}]")),
        }
    }

    /// An expression for the value, which `to` is the type of.
    fn rvalue(&mut self, to: Con, it: &Rvalue) -> Emitted<String> {
        Ok(match it {
            Rvalue::Operand(of) => self.value(of)?,
            Rvalue::Unary(op, _, of) => {
                let (a, ty) = self.operand(of)?;
                self.unary(*op, ty, &a)?
            }
            Rvalue::Binary(op, _, a, b) => {
                let (a, ty) = self.operand(a)?;
                let b = self.value(b)?;
                self.binary(*op, ty, &a, &b)?
            }
            Rvalue::MulAdd(_, a, b, c) => {
                let (a, ty) = self.operand(a)?;
                let (b, c) = (self.value(b)?, self.value(c)?);
                match self.whole.kind(ty) {
                    Kind::Float(bits) => format!("f{bits}_mul_add({a}, {b}, {c})"),
                    Kind::Int(it) => {
                        let u = unsigned(it.bits);
                        format!("(({u})((u128){a} * {b} + {c}))")
                    }
                    _ => return self.unsupported("mul_add of something else"),
                }
            }
            Rvalue::Cast(kind, _, _, of) => {
                let (a, from) = self.operand(of)?;
                self.cast(*kind, from, to, &a)?
            }
            Rvalue::ChooseBits(_, of) => self.value(of)?,
            Rvalue::Construct(ty, variant, fields) => {
                let ty = self.ty(ty)?;
                self.construct(ty, *variant, fields)?
            }
            Rvalue::Extract(of, variant, index) => {
                let (at, ty) = self.bytes_of(of)?;
                let field = self.whole.types.field(ty, *variant, *index).ok_or(TooDeep)?;
                self.load_from(&format!("{at} + {}", field.offset), field.ty, false)?
            }
            Rvalue::VariantOf(of) => {
                let (at, ty) = self.bytes_of(of)?;
                self.whole.variant_number(ty, &at)?
            }
            Rvalue::Load(place) => {
                let (at, ty, any) = self.place(place)?;
                self.load_from(&at, ty, any)?
            }
            Rvalue::AddressOf(place) => self.place(place)?.0,
            Rvalue::VariantAt(place) => {
                let (at, ty, _) = self.place(place)?;
                self.whole.variant_number(ty, &at)?
            }
            Rvalue::SizeOf(ty) => {
                let ty = self.ty(ty)?;
                format!("{}ull", self.size(ty)?)
            }
            Rvalue::AlignOf(ty) => {
                let ty = self.ty(ty)?;
                format!("{}ull", self.whole.types.layout(ty).ok_or(TooDeep)?.align)
            }
            Rvalue::SizeFrom(of) => self.size_from(of, 0)?,
            Rvalue::AlignFrom(of) => self.size_from(of, 1)?,
            Rvalue::ConstValue(index) => {
                let it = self.generic(*index)?;
                format!("{}ull", self.whole.types.as_const(it).ok_or(TooDeep)?)
            }
            Rvalue::IsSame(a, b) => match (self.witness(a)?, self.witness(b)?) {
                (Ok(a), Ok(b)) => format!("((u8){})", (a == b) as u8),
                (a, b) => {
                    let a = a.map_or_else(|it| it, |it| self.table(it));
                    let b = b.map_or_else(|it| it, |it| self.table(it));
                    format!("((u8)({a} == {b}))")
                }
            },
            Rvalue::FunctionPointer(of) => match self.callee(of)? {
                Callee::Known(name) => format!("((ptr){name})"),
                Callee::Address(it) => it,
            },
            Rvalue::CFunctionPointer(id) => self.c_pointer(*id)?,
            Rvalue::TablePointer(index) => {
                let witness = self.generic(*index)?;
                self.table(witness)
            }
            Rvalue::StaticPointer(id) if let Some(function) = self.whole.types.program.c_pointers.get(id) => {
                self.c_pointer(*function)?
            }
            Rvalue::StaticPointer(id) => {
                self.whole.need_static(*id);
                self.uses.insert(Item::Static(*id));
                format!("((ptr)S{id})")
            }
            Rvalue::ThreadLocalPointer(id) => {
                self.whole.need_thread_local(*id);
                self.uses.insert(Item::ThreadLocal(*id));
                format!("((ptr)L{id})")
            }
            Rvalue::Intrinsic(op, operands) => self.intrinsic(to, op, operands)?,
        })
    }

    fn intrinsic(&mut self, to: Con, op: &Intrinsic, operands: &[Operand]) -> Emitted<String> {
        let order = |order: Ordering, weaker: &str| match order {
            Ordering::SeqCst => "__ATOMIC_SEQ_CST".to_owned(),
            Ordering::AcquireRelease => format!("__ATOMIC_{weaker}"),
        };
        if let (Intrinsic::SystemCall(name), _) = (op, ()) {
            let mut arguments = Vec::new();
            for it in operands {
                arguments.push(self.word(it)?);
            }
            self.uses.insert(Item::SystemCall(name.clone(), operands.len()));
            return Ok(format!("sys_{name}({})", arguments.join(", ")));
        }
        Ok(match (op, operands) {
            (Intrinsic::Wide(op, pair), _) => {
                let pair = self.ty(pair)?;
                self.wide(*op, pair, operands)?
            }
            (Intrinsic::FunnelShl | Intrinsic::FunnelShr, [high, low, amount]) => {
                let (high, ty) = self.operand(high)?;
                let (low, amount) = (self.value(low)?, self.value(amount)?);
                let Kind::Int(it) = self.whole.kind(ty) else { return self.unsupported("a funnel shift") };
                let side = if matches!(op, Intrinsic::FunnelShl) { "shl" } else { "shr" };
                format!("{}_funnel_{side}({high}, {low}, (u32){amount})", unsigned(it.bits))
            }
            (Intrinsic::Select(_), [condition, a, b]) => {
                format!("({} ? {} : {})", self.value(condition)?, self.value(a)?, self.value(b)?)
            }
            (Intrinsic::Repeat(ty), [of]) => {
                let ty = self.ty(ty)?;
                let Concrete::Array(element, count) = *self.whole.types.get(ty) else { return Err(TooDeep) };
                if self.size(ty)? == 0 {
                    return self.nothing(ty);
                }
                let (name, own) = (self.c_type(ty)?, self.c_type(element)?);
                let value = self.value(of)?;
                format!(
                    "({{ {name} t_; for (u64 k_ = 0; k_ < {count}ull; k_++) (({own}*)t_.b)[k_] = {value}; t_; }})"
                )
            }
            (Intrinsic::BlackBox(_), [of]) => {
                let (value, ty) = self.operand(of)?;
                let name = self.c_type(ty)?;
                format!("({{ {name} t_ = {value}; __asm__ volatile(\"\" : : \"r\"(&t_) : \"memory\"); t_; }})")
            }
            (Intrinsic::Transmute(..), [of]) => {
                let (value, from) = self.operand(of)?;
                if self.size(from)? != self.size(to)? {
                    return self.unsupported("a transmute to another size");
                }
                if self.size(to)? == 0 {
                    return self.nothing(to);
                }
                let (old, new) = (self.c_type(from)?, self.c_type(to)?);
                if old == new {
                    value
                } else {
                    format!("({{ {old} o_ = {value}; {new} t_; __builtin_memcpy(&t_, &o_, sizeof t_); t_; }})")
                }
            }
            (Intrinsic::Prefetch, [at]) => format!("({{ __builtin_prefetch({}); (unit){{}}; }})", self.value(at)?),
            (Intrinsic::SpinLoop, []) => "({ rt_spin_loop(); (unit){}; })".into(),
            (Intrinsic::Offset, [at, bytes]) => format!("({} + {})", self.value(at)?, self.word(bytes)?),
            (Intrinsic::Distance, [to, from]) => format!("({} - {})", self.word(to)?, self.word(from)?),
            (Intrinsic::Addr | Intrinsic::ExposeProvenance, [at]) => format!("({})", self.word(at)?),
            (Intrinsic::WithAddr, [at, address]) => {
                let (at, address) = (self.value(at)?, self.word(address)?);
                format!("({at} + ({address} - (u64){at}))")
            }
            (Intrinsic::WithExposedProvenance, [address]) => format!("((ptr){})", self.word(address)?),
            (Intrinsic::MapPages, [size]) => format!("rt_map_pages({})", self.word(size)?),
            (Intrinsic::UnmapPages, [at, size]) => {
                format!("({{ rt_unmap_pages({}, {}); (unit){{}}; }})", self.value(at)?, self.word(size)?)
            }
            (Intrinsic::RemapPages, [at, old, new]) => {
                format!("rt_remap_pages({}, {}, {})", self.value(at)?, self.word(old)?, self.word(new)?)
            }
            (Intrinsic::AtomicLoad(o, ty), [at]) => {
                let ty = self.ty(ty)?;
                let name = self.c_type(ty)?;
                format!("__atomic_load_n(({name}*){}, {})", self.value(at)?, order(*o, "ACQUIRE"))
            }
            (Intrinsic::AtomicStore(o, ty), [at, new]) => {
                let ty = self.ty(ty)?;
                let name = self.c_type(ty)?;
                let (at, new) = (self.value(at)?, self.value(new)?);
                format!("({{ __atomic_store_n(({name}*){at}, {new}, {}); (unit){{}}; }})", order(*o, "RELEASE"))
            }
            (Intrinsic::Swap(o, ty), [at, new]) => {
                let ty = self.ty(ty)?;
                let name = self.c_type(ty)?;
                let (at, new) = (self.value(at)?, self.value(new)?);
                format!("__atomic_exchange_n(({name}*){at}, {new}, {})", order(*o, "ACQ_REL"))
            }
            (Intrinsic::CompareExchange(o, ty), [at, old, new]) => {
                let ty = self.ty(ty)?;
                let name = self.c_type(ty)?;
                let (at, old, new) = (self.value(at)?, self.value(old)?, self.value(new)?);
                let (success, failure) = (order(*o, "ACQ_REL"), order(*o, "ACQUIRE"));
                format!(
                    "({{ {name} o_ = {old}; __atomic_compare_exchange_n(({name}*){at}, &o_, {new}, 0, {success}, {failure}); o_; }})"
                )
            }
            (Intrinsic::Fetch(op, o, ty), [at, by]) => {
                let ty = self.ty(ty)?;
                let (name, kind) = (self.c_type(ty)?, self.whole.kind(ty));
                let (at, by) = (self.value(at)?, self.value(by)?);
                let o = order(*o, "ACQ_REL");
                // Pointers move by a number of bytes.
                let word = match kind {
                    Kind::Pointer => "u64".to_owned(),
                    Kind::Int(it) if it.signed && matches!(op, BinaryOp::Min | BinaryOp::Max) => {
                        signed(it.bits).to_owned()
                    }
                    _ => name.clone(),
                };
                let verb = match op {
                    BinaryOp::Add(_) => "add",
                    BinaryOp::Sub(_) => "sub",
                    BinaryOp::BitAnd => "and",
                    BinaryOp::BitOr => "or",
                    BinaryOp::BitXor => "xor",
                    // `!(a & true)` is `a ^ true`, and `!(a & false)` is `true`.
                    BinaryOp::BitNand if kind == Kind::Bool => {
                        return Ok(format!("rt_fetch_bool_nand({at}, {by})"));
                    }
                    BinaryOp::BitNand => "nand",
                    BinaryOp::Min => "min",
                    BinaryOp::Max => "max",
                    _ => return self.unsupported(&format!("an atomic {op:?}")),
                };
                format!("(({name})__atomic_fetch_{verb}(({word}*){at}, ({word}){by}, {o}))")
            }
            (Intrinsic::Fence, []) => "({ __atomic_thread_fence(__ATOMIC_SEQ_CST); (unit){}; })".into(),
            (Intrinsic::Spawn, [entry, argument, size]) => {
                format!("rt_spawn({}, {}, {})", self.value(entry)?, self.value(argument)?, self.word(size)?)
            }
            (Intrinsic::Wait, [at, expected]) => {
                format!("({{ rt_wait({}, {}); (unit){{}}; }})", self.value(at)?, self.value(expected)?)
            }
            (Intrinsic::Wait, [at, expected, nanoseconds]) => format!(
                "({{ rt_wait_for({}, {}, {}); (unit){{}}; }})",
                self.value(at)?,
                self.value(expected)?,
                self.word(nanoseconds)?
            ),
            (Intrinsic::Wake, [at]) => {
                format!("({{ rt_wake({}, 0xffffffffu); (unit){{}}; }})", self.value(at)?)
            }
            (Intrinsic::Wake, [at, count]) => {
                format!("({{ rt_wake({}, {}); (unit){{}}; }})", self.value(at)?, self.value(count)?)
            }
            _ => return self.unsupported(&format!("{op:?} of {} operands", operands.len())),
        })
    }

    fn wide(&mut self, op: WideOp, pair: Con, operands: &[Operand]) -> Emitted<String> {
        let mut values = Vec::new();
        let mut own = None;
        for it in operands {
            let (value, ty) = self.operand(it)?;
            own.get_or_insert(ty);
            values.push(value);
        }
        let Some(Kind::Int(ty)) = own.map(|it| self.whole.kind(it)) else {
            return self.unsupported("a wide operator of something else");
        };
        let u = unsigned(ty.bits);
        let name = if ty.signed { signed(ty.bits) } else { u };
        let verb = match op {
            WideOp::OverflowingAdd => "overflowing_add",
            WideOp::OverflowingSub => "overflowing_sub",
            WideOp::OverflowingMul => "overflowing_mul",
            WideOp::WideningMul => "widening_mul",
            WideOp::WideningCarrylessMul => "widening_carryless_mul",
        };
        match op {
            WideOp::OverflowingAdd | WideOp::OverflowingSub => values.resize(3, "0".into()),
            WideOp::WideningMul => values.resize(4, "0".into()),
            _ => {}
        }
        let first = self.whole.types.field(pair, 0, 0).ok_or(TooDeep)?;
        let second = self.whole.types.field(pair, 0, 1).ok_or(TooDeep)?;
        let (result, second_type) = (self.c_type(pair)?, self.c_type(second.ty)?);
        Ok(format!(
            "({{ {result} t_; {second_type} h_; *({u}*)(t_.b + {}) = {name}_{verb}({}, &h_); \
             *({second_type}*)(t_.b + {}) = h_; t_; }})",
            first.offset,
            values.join(", "),
            second.offset,
        ))
    }

    // ---- Vectors

    fn mask(&mut self, it: &Mask) -> Emitted<String> {
        self.in_lane = true;
        let found = match it {
            Mask::TrueLanes(of) => self.value(of),
            Mask::TopBits(of) => self.operand(of).and_then(|(value, ty)| match self.whole.kind(ty) {
                Kind::Int(it) => Ok(format!("((u8)({value} >> {}))", it.bits - 1)),
                _ => Err(TooDeep),
            }),
            Mask::SetBits(of) => self.value(of).map(|value| format!("((u8)({value} >> i & 1))")),
            Mask::FirstLanes(of) => self.value(of).map(|value| format!("((u8)(i < {value}))")),
        };
        self.in_lane = false;
        found
    }

    fn lanes(&self, ty: Con) -> Emitted<(Con, u64)> {
        match *self.whole.types.get(ty) {
            Concrete::Simd(lane, count) => Ok((lane, count)),
            _ => Err(TooDeep),
        }
    }

    /// An expression for a vector of type `to`, from one for its lane `i`.
    fn build(&mut self, to: Con, lane: impl FnOnce(&mut Self, Con) -> Emitted<String>) -> Emitted<String> {
        let (own, count) = self.lanes(to)?;
        self.in_lane = true;
        let value = lane(self, own);
        self.in_lane = false;
        let (name, lane) = (self.c_type(to)?, self.c_type(own)?);
        Ok(format!("({{ {name} t_; for (u32 i = 0; i < {count}; i++) (({lane}*)t_.b)[i] = {}; t_; }})", value?))
    }

    /// The address of a vector operand's lanes, in their C type.
    fn lanes_of(&mut self, it: &Operand) -> Emitted<(String, Con, u64)> {
        let in_lane = std::mem::replace(&mut self.in_lane, false);
        let found = self.bytes_of(it);
        self.in_lane = in_lane;
        let (at, ty) = found?;
        let (lane, count) = self.lanes(ty)?;
        let name = self.c_type(lane)?;
        Ok((format!("(({name}*)({at}))"), lane, count))
    }

    fn vector(&mut self, to: Con, it: &VectorOp) -> Emitted<String> {
        use VectorOp::*;
        match it {
            EachLane(of) => self.build(to, |this, lane| this.rvalue(lane, of)),
            AllOnesIf(test) => self.build(to, |this, lane| {
                let truth = this.whole.types.intern(Concrete::Bool);
                let test = this.rvalue(truth, test)?;
                let name = this.c_type(lane)?;
                Ok(format!("(({name})(0 - ({name}){test}))"))
            }),
            LaneIndices => self.build(to, |this, lane| Ok(format!("(({})i)", this.c_type(lane)?))),
            Select(mask, a, b) => {
                let mask = self.mask(mask)?;
                self.build(to, |this, _| Ok(format!("({mask} ? {} : {})", this.value(a)?, this.value(b)?)))
            }
            Fold(op, start, of) => {
                let (lanes, lane, count) = self.lanes_of(of)?;
                let start = self.value(start)?;
                let name = self.c_type(lane)?;
                let next = self.binary(*op, lane, "a_", &format!("{lanes}[i]"))?;
                Ok(format!("({{ {name} a_ = {start}; for (u32 i = 0; i < {count}; i++) a_ = {next}; a_; }})"))
            }
            GetLane(of, index) => {
                let (lanes, ..) = self.lanes_of(of)?;
                Ok(format!("{lanes}[{}]", self.word(index)?))
            }
            SetLane(of, index, new) => {
                let (value, _) = self.operand(of)?;
                let (lane, _) = self.lanes(to)?;
                let (name, own) = (self.c_type(to)?, self.c_type(lane)?);
                let (index, new) = (self.word(index)?, self.value(new)?);
                Ok(format!("({{ {name} t_ = {value}; (({own}*)t_.b)[{index}] = {new}; t_; }})"))
            }
            Shuffle(a, b, indices) => {
                let (a, _, count) = self.lanes_of(a)?;
                let (b, ..) = self.lanes_of(b)?;
                let (lane, _) = self.lanes(to)?;
                let (name, own) = (self.c_type(to)?, self.c_type(lane)?);
                let mut out = format!("({{ {name} t_;");
                for (index, from) in indices.iter().enumerate() {
                    let (of, from) = if *from < count { (&a, *from) } else { (&b, from - count) };
                    let _ = write!(out, " (({own}*)t_.b)[{index}] = {of}[{from}];");
                }
                out.push_str(" t_; })");
                Ok(out)
            }
            ShuffleBy(a, b, indices) => {
                let (a, _, count) = self.lanes_of(a)?;
                let (b, ..) = self.lanes_of(b)?;
                self.build(to, |this, _| {
                    let index = this.word(indices)?;
                    Ok(format!("({{ u64 k_ = {index}; k_ < {count} ? {a}[k_] : {b}[k_ - {count}]; }})"))
                })
            }
            Swizzle(block, table, indices) => {
                let (table, lane, count) = self.lanes_of(table)?;
                let zero = self.whole.literal(lane, 0, &mut self.uses)?;
                let (size, start) = match block {
                    Some(size) => (*size, format!("i / {size} * {size} + ")),
                    None => (count, String::new()),
                };
                self.build(to, |this, _| {
                    let index = this.word(indices)?;
                    Ok(format!("({{ u64 k_ = {index}; k_ < {size} ? {table}[{start}k_] : {zero}; }})"))
                })
            }
            ToBools(mask) => {
                let mask = self.mask(mask)?;
                self.build(to, |_, _| Ok(mask))
            }
            ToBitmask(of) => {
                let (lanes, lane, count) = self.lanes_of(of)?;
                let bit = match self.whole.kind(lane) {
                    Kind::Int(it) => format!("({lanes}[i] >> {} & 1)", it.bits - 1),
                    _ => format!("{lanes}[i]"),
                };
                Ok(format!("({{ u64 a_ = 0; for (u32 i = 0; i < {count}; i++) a_ |= (u64){bit} << i; a_; }})"))
            }
            FromArray(of) | ToArray(of) | Reinterpret(of) => {
                let (at, _) = self.bytes_of(of)?;
                let name = self.c_type(to)?;
                Ok(format!("({{ {name} t_; __builtin_memcpy(&t_, {at}, sizeof t_); t_; }})"))
            }
            MaskedLoad(mask, at, fallback) => {
                let mask = self.mask(mask)?;
                let at = self.value(at)?;
                self.build(to, |this, lane| {
                    let name = this.c_type(lane)?;
                    Ok(format!("({mask} ? (({name}*){at})[i] : {})", this.value(fallback)?))
                })
            }
            Gather(mask, at, fallback) => {
                let mask = self.mask(mask)?;
                self.build(to, |this, lane| {
                    let name = this.c_type(lane)?;
                    Ok(format!("({mask} ? *({name}*){} : {})", this.value(at)?, this.value(fallback)?))
                })
            }
            MaskedStore(mask, at, source) => {
                let mask = self.mask(mask)?;
                let (lanes, lane, count) = self.lanes_of(source)?;
                let (name, at) = (self.c_type(lane)?, self.value(at)?);
                Ok(format!(
                    "({{ for (u32 i = 0; i < {count}; i++) if ({mask}) (({name}*){at})[i] = {lanes}[i]; (unit){{}}; }})"
                ))
            }
            Scatter(mask, at, source) => {
                let mask = self.mask(mask)?;
                let (lanes, lane, count) = self.lanes_of(source)?;
                let (name, (at, ..)) = (self.c_type(lane)?, self.lanes_of(at)?);
                Ok(format!(
                    "({{ for (u32 i = 0; i < {count}; i++) if ({mask}) *({name}*){at}[i] = {lanes}[i]; (unit){{}}; }})"
                ))
            }
            Sha256Rounds(state, words) => {
                let ((state, _), (words, _)) = (self.bytes_of(state)?, self.bytes_of(words)?);
                let name = self.c_type(to)?;
                Ok(format!("({{ {name} t_; rt_sha256_rounds(t_.b, {state}, {words}); t_; }})"))
            }
            Sha256Schedule(words) => {
                let (words, _) = self.bytes_of(words)?;
                let name = self.c_type(to)?;
                Ok(format!("({{ {name} t_; rt_sha256_schedule(t_.b, {words}); t_; }})"))
            }
        }
    }

    // ---- Statements

    /// Goes to the label that the tag names. One that isn't there, or is where `Coroutine.antt` doesn't look
    /// for it, aborts.
    fn resume(&mut self, it: &Resume, body: &Body) -> Emitted<()> {
        self.try_statement(&Statement::Assign(it.local, Rvalue::Load(it.tag.clone())))?;
        add_labels(body, &mut self.resumes_at);
        let _ = writeln!(self.out, "switch (v{}) {{", it.local);
        for number in self.resumes_at.range(..it.label_count) {
            let _ = writeln!(self.out, "case {number}: goto R{number};");
        }
        self.out.push_str("default: rt_abort(USER_ABORT);\n}\n");
        self.resumes_at.retain(|number| *number < it.label_count);
        Ok(())
    }

    fn body(&mut self, body: &Body) {
        for it in body {
            self.statement(it);
        }
    }

    fn statement(&mut self, it: &Statement) {
        let start = self.out.len();
        let labels = if self.resumes_at.is_empty() { None } else { Some(self.resumes_at.clone()) };
        if self.try_statement(it).is_err() {
            self.out.truncate(start);
            self.resumes_at = labels.unwrap_or_default();
            self.out.push_str("rt_abort(TYPE_OVERFLOW);\n");
        }
    }

    /// Assigns to a local, or only does what the expression does if it has no bits.
    fn set(&mut self, local: Local, value: &str) -> Emitted<()> {
        let ty = self.locals[local as usize];
        if self.size(ty)? == 0 {
            if !value.ends_with("{}") {
                let _ = writeln!(self.out, "(void)({value});");
            }
        } else {
            let _ = writeln!(self.out, "v{local} = {value};");
        }
        Ok(())
    }

    fn jump(&mut self, depth: u32) -> Emitted<()> {
        let at = self.labels.len().checked_sub(1 + depth as usize).ok_or(TooDeep)?;
        self.labels[at].1 = true;
        let _ = writeln!(self.out, "goto B{};", self.labels[at].0);
        Ok(())
    }

    fn try_statement(&mut self, it: &Statement) -> Emitted<()> {
        match it {
            Statement::Assign(local, of) => {
                let value = self.rvalue(self.locals[*local as usize], of)?;
                self.set(*local, &value)?;
            }
            Statement::Store(place, of) => {
                let (at, ty, any) = self.place(place)?;
                let value = self.value(of)?;
                if self.size(ty)? > 0 {
                    let name = self.c_type(ty)?;
                    let _ = if any {
                        writeln!(self.out, "{{ {name} u_ = {value}; __builtin_memcpy({at}, &u_, sizeof u_); }}")
                    } else {
                        writeln!(self.out, "*({name}*)({at}) = {value};")
                    };
                }
            }
            Statement::Vector(local, of) => {
                let value = self.vector(self.locals[*local as usize], of)?;
                self.set(*local, &value)?;
            }
            Statement::Bulk(local, op, operands) => {
                let [first, second, size] = &operands[..] else { return Err(TooDeep) };
                let (first, second, size) = (self.value(first)?, self.value(second)?, self.word(size)?);
                let _ = match op {
                    BulkOp::CopyBytes => writeln!(self.out, "__builtin_memmove({first}, {second}, {size});"),
                    BulkOp::CopyNonoverlapping => {
                        writeln!(self.out, "__builtin_memcpy({first}, {second}, {size});")
                    }
                    BulkOp::FillBytes => writeln!(self.out, "__builtin_memset({first}, {second}, {size});"),
                    BulkOp::CompareBytes => {
                        return self.set(*local, &format!("rt_compare({first}, {second}, {size})"));
                    }
                };
            }
            Statement::Call(local, FunctionRef::IndirectC(pointer), arguments) => {
                let callee = self.value(pointer)?;
                self.foreign_call(*local, &callee, None, arguments)?;
            }
            Statement::Call(local, FunctionRef::Function(id, _), arguments)
                if let Some(foreign) = self.whole.types.program.foreign.get(id).cloned() =>
            {
                match (foreign, &arguments[..]) {
                    (Foreign::FirstArgument, [first, rest @ ..]) => {
                        // It is a struct that holds only the pointer.
                        let (value, ty) = self.operand(first)?;
                        let name = self.c_type(ty)?;
                        let callee = format!("({{ {name} c_ = {value}; *(ptr*)&c_; }})");
                        self.foreign_call(*local, &callee, None, rest)?;
                    }
                    (Foreign::FirstArgument, []) => return Err(TooDeep),
                    (Foreign::Symbol(symbol), _) => {
                        let callee = self.foreign_name(*id);
                        self.foreign_call(*local, &callee, Some(&symbol), arguments)?;
                    }
                }
            }
            Statement::Call(local, of, arguments) => {
                let mut values = Vec::new();
                let mut types = Vec::new();
                for it in arguments {
                    let (value, ty) = self.operand(it)?;
                    values.push(value);
                    types.push(self.c_type(ty)?);
                }
                // The cast changes nothing, unless the callee has no code, and so no types.
                let (Callee::Known(callee) | Callee::Address(callee)) = self.callee(of)?;
                let result = self.c_type(self.locals[*local as usize])?;
                let types = if types.is_empty() { "void".into() } else { types.join(", ") };
                let callee = format!("(({result} (*)({types})){callee})");
                self.set(*local, &format!("{callee}({})", values.join(", ")))?;
            }
            Statement::ReadConstant(local, witness, _, index) => {
                let ty = self.locals[*local as usize];
                let value = match self.witness(witness)? {
                    Ok(witness) => {
                        let (held, _) = self.whole.constant_of(witness, *index).ok_or(TooDeep)?;
                        match held {
                            Held::Static(id) => {
                                self.whole.need_static(id);
                                self.uses.insert(Item::Static(id));
                                self.load_from(&format!("(ptr)S{id}"), ty, false)?
                            }
                            Held::Number(n) => format!("{n}ull"),
                        }
                    }
                    // Its part 0 is where the pointers to its constants are.
                    Err(table) => self.load_from(&format!("((ptr**){table})[0][{index}]"), ty, false)?,
                };
                self.set(*local, &value)?;
            }
            Statement::WithStorage(local, ty, body) => {
                let ty = self.ty(ty)?;
                let layout = self.whole.types.layout(ty).ok_or(TooDeep)?;
                let name = self.fresh();
                let (size, align) = (layout.size.max(1), layout.align);
                let _ = writeln!(self.out, "{{ _Alignas({align}) u8 s{name}[{size}]; v{local} = s{name};");
                self.body(body);
                self.out.push_str("}\n");
            }
            Statement::WithWitness(it) => self.with_witness(it)?,
            Statement::Cond(of, yes, no) => {
                let value = self.value(of)?;
                let _ = writeln!(self.out, "if ({value}) {{");
                self.body(yes);
                if !no.is_empty() {
                    self.out.push_str("} else {\n");
                    self.body(no);
                }
                self.out.push_str("}\n");
            }
            Statement::Switch(of, arms, otherwise) => {
                let (value, ty) = self.operand(of)?;
                let bits = match self.whole.kind(ty) {
                    Kind::Int(it) => it.bits,
                    _ => 8,
                };
                let mut closing = "}\n";
                if bits > 64 {
                    // C has no switch on these.
                    let _ = write!(self.out, "{{ u128 k_ = {value}; ");
                    closing = "}}\n";
                    for (keys, body) in arms {
                        let tests: Vec<String> =
                            keys.iter().map(|key| format!("k_ == {}", number(bits, *key))).collect();
                        let test = if tests.is_empty() { "0".into() } else { tests.join(" || ") };
                        let _ = writeln!(self.out, "if ({test}) {{");
                        self.body(body);
                        self.out.push_str("} else ");
                    }
                    self.out.push_str("{\n");
                } else {
                    let _ = writeln!(self.out, "switch ({value}) {{");
                    // The first arm that has a key takes it.
                    let mut seen = BTreeSet::new();
                    for (keys, body) in arms {
                        let keys: Vec<u128> = keys.iter().copied().filter(|key| seen.insert(*key)).collect();
                        if keys.is_empty() {
                            continue;
                        }
                        for key in keys {
                            let _ = write!(self.out, "case {}: ", number(bits, key));
                        }
                        self.out.push_str("{\n");
                        self.body(body);
                        self.out.push_str("} break;\n");
                    }
                    self.out.push_str("default:;\n");
                }
                self.body(otherwise);
                self.out.push_str(closing);
            }
            Statement::Block(body) => {
                let name = self.fresh();
                self.labels.push((name, false));
                self.out.push_str("{\n");
                self.body(body);
                self.out.push('}');
                if let Some((_, true)) = self.labels.pop() {
                    let _ = write!(self.out, " B{name}:;");
                }
                self.out.push('\n');
            }
            Statement::Loop(body) => {
                let name = self.fresh();
                self.labels.push((name, false));
                self.out.push_str("for (;;) {\n");
                self.body(body);
                if let Some((_, true)) = self.labels.pop() {
                    let _ = write!(self.out, "B{name}:;");
                }
                self.out.push_str("}\n");
            }
            Statement::Exit(depth) => self.jump(*depth)?,
            Statement::Return(of) => {
                let value = self.value(of)?;
                let _ = writeln!(self.out, "return {value};");
            }
            Statement::Label(number) => {
                if self.resumes_at.remove(number) {
                    let _ = writeln!(self.out, "R{number}:;");
                }
            }
            Statement::Abort(kind) => {
                let kind = match kind {
                    AbortKind::User => "USER_ABORT",
                    AbortKind::StackOverflow => "STACK_OVERFLOW",
                    AbortKind::HeapOverflow => "HEAP_OVERFLOW",
                    AbortKind::TypeOverflow => "TYPE_OVERFLOW",
                    AbortKind::TableOverflow => "TABLE_OVERFLOW",
                };
                let _ = writeln!(self.out, "rt_abort({kind});");
            }
            Statement::Unreachable => self.out.push_str("rt_unreachable();\n"),
        }
        Ok(())
    }

    /// The body, for each table of that trait that the program has.
    fn with_witness(&mut self, it: &WithWitness) -> Emitted<()> {
        let table = self.value(&it.table)?;
        self.dispatches.insert(it.of_trait);
        let name = self.fresh();
        let _ = writeln!(self.out, "{{ ptr t{name} = {table};");
        for witness in self.whole.tables_of(it.of_trait) {
            let (terms, locals) = (self.environment.len(), self.locals.len());
            let start = self.out.len();
            let address = self.table(witness);
            let _ = writeln!(self.out, "if (t{name} == {address}) {{");
            self.environment.push(Some(witness));
            let mut environment = std::mem::take(&mut self.environment);
            self.whole.types.add_terms(&it.terms, &mut environment);
            self.environment = environment;
            let entered = self.enter(&it.variables);
            if entered.is_ok() {
                self.body(&it.body);
            } else {
                self.out.truncate(start);
                let _ = writeln!(self.out, "if (t{name} == {address}) {{ rt_abort(TYPE_OVERFLOW);");
            }
            self.environment.truncate(terms);
            self.locals.truncate(locals);
            self.out.push_str("} else ");
        }
        self.out.push_str("rt_no_method(); }\n");
        Ok(())
    }

    fn enter(&mut self, variables: &[Ty]) -> Emitted<()> {
        if self.environment.iter().any(Option::is_none) {
            return Err(TooDeep);
        }
        for ty in variables {
            let name = self.add_local(ty)?;
            let _ = write!(self.out, "{name} v{}; ", self.locals.len() - 1);
        }
        Ok(())
    }
}

enum Callee {
    Known(String),
    Address(String),
}

/// Where a witness's constant is.
pub enum Held {
    Static(Id),
    Number(u64),
}
