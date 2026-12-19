// SPDX-License-Identifier: GPL-3.0-only

//! Reads the `.mir` files that the compiler's `mir` step writes, and those of `verdict --mir`.
//!
//! The first is the line `rattle HASH mir`, the versions of what it was made from, the limits, and an encoded
//! `(Unit, Foreign)`, each with its checksum. The second is the `MirFile` of `compiler/cli/src/mir_file.rt`, a whole
//! program. The container is `compiler/encoding`'s, and each item is stored as `compiler/mir/src` says: an enum is the
//! number of its variant and then its fields.

use crate::mir::*;
use crate::text::Result;
use std::rc::Rc;

const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x100_0000_01b3;

/// The id of an item in a module or a crate. `None` is the parent of the crates' root modules.
pub fn child(parent: Option<u64>, name: &str) -> u64 {
    let mix = |hash: u64, byte: u8| (hash ^ u64::from(byte)).wrapping_mul(FNV_PRIME);
    mix(name.bytes().fold(parent.unwrap_or(FNV_OFFSET_BASIS), mix), 0xff)
}

/// The sum after each value that the compiler stores, as in `compiler/encoding/src/checksum.rt`.
fn checksum(bytes: &[u8]) -> u64 {
    const FOR_WORD: u64 = 0xd6b1_4c93_7e25_a8f7;
    const FOR_STATE: u64 = 0x8f3a_d52c_69e4_1b7d;
    let mix = |state: u64, word: u64| {
        (state ^ word.wrapping_mul(FOR_WORD)).rotate_left(29).wrapping_mul(FOR_STATE)
    };
    let mut lanes = [FOR_STATE; 4];
    let mut add = |block: &[u8; 32]| {
        for (lane, word) in lanes.iter_mut().zip(block.as_chunks::<8>().0) {
            *lane = mix(*lane, u64::from_le_bytes(*word));
        }
    };
    let (blocks, rest) = bytes.as_chunks::<32>();
    blocks.iter().for_each(&mut add);
    let mut last = [0; 32];
    last[..rest.len()].copy_from_slice(rest);
    add(&last);
    lanes.into_iter().fold(bytes.len() as u64, mix)
}

/// Whether a file is one of these.
pub fn is_binary(bytes: &[u8]) -> bool {
    let line = bytes.split(|it| *it == b'\n').next().unwrap_or_default();
    line.starts_with(b"rattle ") && line.ends_with(b" mir")
}

struct Reader<'a> {
    bytes: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8]> {
        let Some((first, rest)) = self.bytes.split_at_checked(count) else {
            return Err(format!("it ends too soon, {} bytes before {count} more", self.bytes.len()));
        };
        self.bytes = rest;
        Ok(first)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut out = [0; N];
        out.copy_from_slice(self.take(N)?);
        Ok(out)
    }

    fn byte(&mut self) -> Result<u8> {
        Ok(self.array::<1>()?[0])
    }

    /// Numbers that are often small take one byte, or 255 and then four.
    fn u32(&mut self) -> Result<u32> {
        match self.byte()? {
            255 => Ok(u32::from_le_bytes(self.array()?)),
            small => Ok(u32::from(small)),
        }
    }

    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.array()?))
    }

    fn u128(&mut self) -> Result<u128> {
        match self.byte()? {
            0 => Ok(u128::from(self.u32()?)),
            1 => Ok(u128::from(self.u64()?)),
            2 => Ok(u128::from_le_bytes(self.array()?)),
            other => wrong("a number", other),
        }
    }

    fn i64(&mut self) -> Result<i128> {
        let is_negative = self.flag()?;
        let distance = i128::from(self.u64()?);
        Ok(if is_negative { -1 - distance } else { distance })
    }

    fn flag(&mut self) -> Result<bool> {
        Ok(self.byte()? != 0)
    }

    /// A value before its checksum, which is the last of it unless its size is given.
    fn summed(&mut self, size: Option<usize>) -> Result<Reader<'a>> {
        let size = size.unwrap_or(self.bytes.len().saturating_sub(8));
        let value = self.take(size)?;
        if self.u64()? != checksum(value) {
            return Err("its checksum is wrong".into());
        }
        Ok(Reader { bytes: value })
    }

    /// Bytes after their count, which has four bytes.
    fn counted(&mut self) -> Result<Reader<'a>> {
        let count = u32::from_le_bytes(self.array()?);
        Ok(Reader { bytes: self.take(count as usize)? })
    }

    fn text(&mut self) -> Result<&'a str> {
        let count = self.u32()?;
        std::str::from_utf8(self.take(count as usize)?).map_err(|why| why.to_string())
    }

    fn end(&self) -> Result<()> {
        if self.bytes.is_empty() { Ok(()) } else { Err(format!("{} bytes too many", self.bytes.len())) }
    }

    /// The elements of a list, whose bytes are counted too.
    fn raw_list(&mut self) -> Result<(u32, Reader<'a>)> {
        match self.u32()? {
            0 => Ok((0, Reader { bytes: &[] })),
            more => Ok((more - 1, self.counted()?)),
        }
    }
}

fn wrong<T>(wanted: &str, found: u8) -> Result<T> {
    Err(format!("expected {wanted}, but found number {found}"))
}

pub struct Decoder<'p, 'a> {
    program: &'p mut Program,
    input: Reader<'a>,
}

/// Adds a file's items to a program.
pub fn read(file: &[u8], program: &mut Program) -> Result<()> {
    let line = file.iter().position(|it| *it == b'\n').ok_or("it has no first line")?;
    let mut input = Reader { bytes: &file[line + 1..] };
    let versions = input.u64()?;
    input.take(usize::try_from(versions).map_err(|why| why.to_string())?)?;
    program.max_type_depth = u32::from_le_bytes(input.summed(Some(4))?.array()?);
    let mut value = input.summed(None)?;
    input = std::mem::replace(&mut value, input);
    value.end()?;

    unit(&mut input, program)?;
    // These are the names of foreign functions, which the crossings have too.
    for _ in 0..input.u32()? {
        input.text()?;
    }
    input.end()
}

/// Adds the items of a file that a verdict wrote, and gives the program's `main`.
pub fn read_program(file: &[u8], program: &mut Program) -> Result<Id> {
    let mut whole = Reader { bytes: file };
    let mut input = whole.summed(None)?;
    program.max_type_depth = u32::from_le_bytes(input.array()?);
    let main = input.u64()?;
    for _ in 0..input.u32()? {
        unit(&mut input, program)?;
    }
    // What is left are hints for the proved compiler's optimizer.
    Ok(program.ids.intern(&main.to_string()))
}

fn unit(input: &mut Reader, program: &mut Program) -> Result<()> {
    for _ in 0..input.u32()? {
        let (id, name) = (input.u64()?, input.text()?);
        let item = input.counted()?;
        add(program, id, name, item, |it| it.function().map(Declaration::Function))?;
    }
    for _ in 0..input.u32()? {
        let (id, name) = (input.u64()?, input.text()?);
        let item = input.counted()?;
        add(program, id, name, item, |it| it.declaration())?;
    }
    Ok(())
}

enum Declaration {
    Function(Function),
    Type(TypeDefinition),
    Impl(Impl),
    ThreadLocal(ThreadLocal),
    Static(Static),
}

fn add(
    program: &mut Program,
    number: u64,
    name: &str,
    input: Reader,
    read: impl FnOnce(&mut Decoder) -> Result<Declaration>,
) -> Result<()> {
    let id = program.ids.intern(&number.to_string());
    let mut decoder = Decoder { program, input };
    let item = read(&mut decoder).and_then(|it| decoder.input.end().map(|()| it));
    let item = item.map_err(|why| format!("{name}: {why}"))?;
    program.paths.insert(id, name.to_owned());
    match item {
        Declaration::Function(it) => drop(program.functions.entry(id).or_insert_with(|| Rc::new(it))),
        Declaration::Type(it) => drop(program.types.entry(id).or_insert_with(|| Rc::new(it))),
        Declaration::Impl(it) => drop(program.impls.entry(id).or_insert_with(|| Rc::new(it))),
        Declaration::ThreadLocal(it) => drop(program.thread_locals.entry(id).or_insert_with(|| Rc::new(it))),
        Declaration::Static(it) => {
            if let Some(bytes) = bytes_of(&it.initial) {
                add_crossing(program, number, &bytes).map_err(|why| format!("{name}: {why}"))?;
            }
            program.statics.entry(id).or_insert_with(|| Rc::new(it));
        }
    }
    Ok(())
}

/// A constant that is an array of bytes.
fn bytes_of(it: &Constant) -> Option<Vec<u8>> {
    let Constant::Aggregate(_, _, elements) = it else { return None };
    let byte = |it: &Constant| match it {
        Constant::Scalar(Ty::Int(ty), it) if ty.bits == 8 => u8::try_from(*it).ok(),
        _ => None,
    };
    if elements.len() < 8 {
        return None;
    }
    elements.iter().map(byte).collect()
}

/// Adds what a constant says of a function at the border with C, if it is for that.
fn add_crossing(program: &mut Program, constant: u64, bytes: &[u8]) -> Result<()> {
    let mut input = Reader { bytes };
    let function = input.u64()?;
    if child(Some(function), "extern-crossing") != constant {
        return Ok(());
    }
    let mut input = input.summed(None)?;
    let name = input.text()?;
    let role = match input.byte()? {
        0 => Role::Import,
        1 => Role::ShimImport,
        2 => Role::CallOfPointer,
        3 => Role::Entry,
        4 => Role::ThreadEnd,
        other => return wrong("a role", other),
    };
    let symbol = match input.byte()? {
        0 => None,
        1 => Some(input.text()?.to_owned()),
        other => return wrong("an option", other),
    };
    // It goes on with the signature, which the function has too.
    let adapter = child(Some(child(None, "extern")), &format!("{name}::adapter"));
    let adapter = program.ids.intern(&adapter.to_string());
    let function = program.ids.intern(&function.to_string());
    program.crossings.insert(function, Crossing { role, symbol, adapter });
    Ok(())
}

impl<'a> Decoder<'_, 'a> {
    fn u32(&mut self) -> Result<u32> {
        self.input.u32()
    }

    fn id(&mut self) -> Result<Id> {
        Ok(self.program.ids.intern(&self.input.u64()?.to_string()))
    }

    fn list<T>(&mut self, mut read: impl FnMut(&mut Decoder<'_, 'a>) -> Result<T>) -> Result<Vec<T>> {
        let (count, input) = self.input.raw_list()?;
        let mut inner = Decoder { program: self.program, input };
        let mut items = Vec::new();
        for _ in 0..count {
            items.push(read(&mut inner)?);
        }
        inner.input.end()?;
        Ok(items)
    }

    fn option<T>(&mut self, read: impl FnOnce(&mut Self) -> Result<T>) -> Result<Option<T>> {
        match self.input.byte()? {
            0 => Ok(None),
            1 => Ok(Some(read(self)?)),
            other => wrong("an option", other),
        }
    }

    fn int_type(&mut self) -> Result<IntTy> {
        match self.input.byte()? {
            it @ 0..5 => Ok(IntTy::unsigned(8 << it)),
            it @ 5..10 => Ok(IntTy::signed(8 << (it - 5))),
            other => wrong("an integer type", other),
        }
    }

    fn format(&mut self) -> Result<u32> {
        match self.input.byte()? {
            0 => Ok(32),
            1 => Ok(64),
            other => wrong("a float's format", other),
        }
    }

    fn ty(&mut self) -> Result<Ty> {
        Ok(match self.input.byte()? {
            0 => Ty::Unit,
            1 => Ty::Bool,
            2 => Ty::Usize,
            3 => Ty::Isize,
            4 => Ty::RawPointer,
            5 => Ty::NonNull,
            6 => Ty::Int(self.int_type()?),
            7 => Ty::Float(self.format()?),
            8 => Ty::MaybeNan(self.format()?),
            9 => Ty::Generic(self.u32()?),
            other => return wrong("a type", other),
        })
    }

    fn types(&mut self) -> Result<Vec<Ty>> {
        self.list(|it| it.ty())
    }

    fn indices(&mut self) -> Result<Vec<Index>> {
        self.list(|it| it.u32())
    }

    fn term(&mut self) -> Result<Term> {
        Ok(match self.input.byte()? {
            0 => Term::Type(self.ty()?),
            1 => Term::Type(Ty::Array(Box::new(self.ty()?), self.input.u64()?)),
            2 => Term::Type(Ty::Simd(Box::new(self.ty()?), u64::from(self.u32()?))),
            3 => Term::Type(Ty::MaybeUninit(Box::new(self.ty()?))),
            4 => Term::Named(self.id()?, self.indices()?),
            5 => Term::Const(u128::from(self.input.u64()?)),
            6 => Term::Array(self.u32()?, self.u32()?),
            7 => Term::Simd(self.u32()?, self.u32()?),
            8 => Term::Impl(self.id()?, self.indices()?),
            9 => Term::Part(self.u32()?, self.u32()?),
            10 => Term::Apply(self.u32()?, self.indices()?),
            other => return wrong("a term", other),
        })
    }

    fn terms(&mut self) -> Result<Vec<Term>> {
        self.list(|it| it.term())
    }

    fn generics(&mut self) -> Result<Generics> {
        Ok(Generics { parameter_count: self.u32()?, terms: self.terms()? })
    }

    fn operand(&mut self) -> Result<Operand> {
        Ok(match self.input.byte()? {
            0 => Operand::Copy(self.u32()?),
            1 => Operand::Constant(self.ty()?, u128::from(self.input.u64()?)),
            2 => Operand::Constant(self.ty()?, self.input.u128()?),
            other => return wrong("an operand", other),
        })
    }

    fn operands(&mut self) -> Result<Vec<Operand>> {
        self.list(|it| it.operand())
    }

    fn place(&mut self) -> Result<Place> {
        let place = Place::Deref(self.operand()?, self.ty()?);
        let projections = self.list(|it| {
            Ok(match it.input.byte()? {
                0 => Projection::Field(it.u32()?, it.u32()?),
                1 => Projection::Element(it.operand()?),
                2 => Projection::Further(it.operand()?),
                3 => Projection::Unaligned,
                other => return wrong("a projection", other),
            })
        })?;
        Ok(projections.into_iter().fold(place, |of, it| {
            let of = Box::new(of);
            match it {
                Projection::Field(variant, index) => Place::Field(of, variant, index),
                Projection::Element(index) => Place::Element(of, index),
                Projection::Further(count) => Place::Further(of, count),
                Projection::Unaligned => Place::Unaligned(of),
            }
        }))
    }

    fn generic(&mut self) -> Result<GenericArg> {
        Ok(match self.input.byte()? {
            0 => GenericArg::Known(self.u32()?),
            1 => GenericArg::FromTable(self.operand()?),
            2 => GenericArg::TablePart(self.operand()?, self.u32()?),
            other => return wrong("a generic argument", other),
        })
    }

    fn generic_list(&mut self) -> Result<Vec<GenericArg>> {
        self.list(|it| it.generic())
    }

    fn function_ref(&mut self) -> Result<FunctionRef> {
        Ok(match self.input.byte()? {
            0 => FunctionRef::Function(self.id()?, self.generic_list()?),
            1 => FunctionRef::Method(self.generic()?, self.id()?, self.u32()?, self.generic_list()?),
            2 => FunctionRef::Indirect(self.operand()?),
            3 => FunctionRef::IndirectC(self.operand()?),
            other => return wrong("a function", other),
        })
    }

    fn mode(&mut self) -> Result<Mode> {
        Ok(match self.input.byte()? {
            0 => Mode::Strict,
            1 => Mode::Wrapping,
            2 => Mode::Saturating,
            3 => Mode::AnyNan,
            other => return wrong("a mode", other),
        })
    }

    fn unary(&mut self) -> Result<UnaryOp> {
        Ok(match self.input.byte()? {
            0 => UnaryOp::Neg,
            1 => UnaryOp::Not,
            2 => UnaryOp::Abs(self.mode()?),
            3 => UnaryOp::LeadingZeros,
            4 => UnaryOp::TrailingZeros,
            5 => UnaryOp::CountOnes,
            6 => UnaryOp::SwapBytes,
            7 => UnaryOp::ReverseBits,
            8 => UnaryOp::IsNan,
            9 => UnaryOp::Canonical,
            10 => {
                self.mode()?;
                UnaryOp::Sqrt
            }
            11 => {
                self.mode()?;
                UnaryOp::ToWhole(match self.input.byte()? {
                    0 => Rounding::TowardZero,
                    1 => Rounding::TowardNegative,
                    2 => Rounding::TowardPositive,
                    3 => Rounding::TiesAway,
                    4 => Rounding::TiesEven,
                    other => return wrong("a rounding", other),
                })
            }
            other => return wrong("an operator", other),
        })
    }

    fn binary(&mut self) -> Result<BinaryOp> {
        use BinaryOp::*;
        Ok(match self.input.byte()? {
            0 => Add(self.mode()?),
            1 => Sub(self.mode()?),
            2 => Mul(self.mode()?),
            3 => Div(self.mode()?),
            4 => Rem(self.mode()?),
            5 => self.mode().map(|_| Min)?,
            6 => self.mode().map(|_| Max)?,
            7 => self.mode().map(|_| Minimum)?,
            8 => self.mode().map(|_| Maximum)?,
            9 => CopySign,
            10 => BitAnd,
            11 => BitOr,
            12 => BitXor,
            13 => BitNand,
            14 => Shl(self.mode()?),
            15 => Shr(self.mode()?),
            16 => RotateLeft,
            17 => RotateRight,
            18 => BitDeposit,
            19 => BitExtract,
            20 => CarrylessMul,
            21 => Eq,
            22 => Ne,
            23 => Lt,
            24 => Le,
            25 => Gt,
            26 => Ge,
            27 => ThreeWay,
            other => return wrong("an operator", other),
        })
    }

    fn ordering(&mut self) -> Result<Ordering> {
        Ok(match self.input.byte()? {
            0 => Ordering::AcquireRelease,
            1 => Ordering::SeqCst,
            other => return wrong("an ordering", other),
        })
    }

    fn intrinsic(&mut self) -> Result<Intrinsic> {
        use crate::mir::Intrinsic::*;
        Ok(match self.input.byte()? {
            0 => {
                let op = match self.input.byte()? {
                    0 => WideOp::OverflowingAdd,
                    1 => WideOp::OverflowingSub,
                    2 => WideOp::OverflowingMul,
                    3 => WideOp::WideningMul,
                    4 => WideOp::WideningCarrylessMul,
                    other => return wrong("a wide operator", other),
                };
                Wide(op, self.ty()?)
            }
            1 => FunnelShl,
            2 => FunnelShr,
            3 => Select(self.ty()?),
            4 => Repeat(self.ty()?),
            5 => BlackBox(self.ty()?),
            6 => Transmute(self.ty()?, self.ty()?),
            7 => Prefetch,
            8 => SpinLoop,
            9 => Offset,
            10 => Distance,
            11 => Addr,
            12 => WithAddr,
            13 => ExposeProvenance,
            14 => WithExposedProvenance,
            15 => MapPages,
            16 => UnmapPages,
            17 => AtomicLoad(self.ordering()?, self.ty()?),
            18 => AtomicStore(self.ordering()?, self.ty()?),
            19 => Swap(self.ordering()?, self.ty()?),
            20 => CompareExchange(self.ordering()?, self.ty()?),
            21 => Fetch(self.binary()?, self.ordering()?, self.ty()?),
            22 => Fence,
            23 => Spawn,
            24 => Wait,
            25 => Wake,
            26 => {
                let name = self.input.counted()?.bytes;
                SystemCall(String::from_utf8(name.to_vec()).map_err(|why| why.to_string())?)
            }
            27 => RemapPages,
            other => return wrong("an intrinsic", other),
        })
    }

    fn cast(&mut self, kind: CastKind) -> Result<Rvalue> {
        Ok(Rvalue::Cast(kind, self.ty()?, self.ty()?, self.operand()?))
    }

    fn rvalue(&mut self) -> Result<Rvalue> {
        Ok(match self.input.byte()? {
            0 => Rvalue::Operand(self.operand()?),
            1 => Rvalue::Unary(self.unary()?, self.ty()?, self.operand()?),
            2 => Rvalue::Binary(self.binary()?, self.ty()?, self.operand()?, self.operand()?),
            3 => {
                self.mode()?;
                Rvalue::MulAdd(self.ty()?, self.operand()?, self.operand()?, self.operand()?)
            }
            4 => self.cast(CastKind::Exact)?,
            5 => self.cast(CastKind::Truncating)?,
            6 => self.cast(CastKind::Saturating)?,
            7 => self.cast(CastKind::Bits)?,
            8 => {
                self.mode()?;
                self.cast(CastKind::Rounding)?
            }
            9 => Rvalue::ChooseBits(self.format()?, self.operand()?),
            10 => Rvalue::Construct(self.ty()?, self.u32()?, self.operands()?),
            11 => Rvalue::Extract(self.operand()?, self.u32()?, self.u32()?),
            12 => Rvalue::VariantOf(self.operand()?),
            13 => Rvalue::Load(self.place()?),
            14 => Rvalue::AddressOf(self.place()?),
            15 => Rvalue::VariantAt(self.place()?),
            16 => Rvalue::SizeOf(self.ty()?),
            17 => Rvalue::AlignOf(self.ty()?),
            18 => Rvalue::SizeFrom(self.generic()?),
            19 => Rvalue::AlignFrom(self.generic()?),
            20 => Rvalue::ConstValue(self.u32()?),
            21 => Rvalue::IsSame(self.generic()?, self.generic()?),
            22 => Rvalue::FunctionPointer(self.function_ref()?),
            23 => Rvalue::CFunctionPointer(self.id()?),
            24 => Rvalue::TablePointer(self.u32()?),
            25 => Rvalue::StaticPointer(self.id()?),
            26 => Rvalue::ThreadLocalPointer(self.id()?),
            27 => Rvalue::Intrinsic(self.intrinsic()?, self.operands()?),
            other => return wrong("an expression", other),
        })
    }

    fn mask(&mut self) -> Result<Mask> {
        Ok(match self.input.byte()? {
            0 => Mask::TrueLanes(self.operand()?),
            1 => Mask::TopBits(self.operand()?),
            2 => Mask::SetBits(self.operand()?),
            3 => Mask::FirstLanes(self.operand()?),
            other => return wrong("a mask", other),
        })
    }

    fn vector(&mut self) -> Result<VectorOp> {
        use VectorOp::*;
        Ok(match self.input.byte()? {
            0 => EachLane(self.rvalue()?),
            1 => AllOnesIf(self.rvalue()?),
            2 => LaneIndices,
            3 => Select(self.mask()?, self.operand()?, self.operand()?),
            4 => Fold(self.binary()?, self.operand()?, self.operand()?),
            5 => GetLane(self.operand()?, self.operand()?),
            6 => SetLane(self.operand()?, self.operand()?, self.operand()?),
            7 => Shuffle(self.operand()?, self.operand()?, self.list(|it| it.u32().map(u64::from))?),
            8 => ShuffleBy(self.operand()?, self.operand()?, self.operand()?),
            9 => Swizzle(self.option(|it| it.u32().map(u64::from))?, self.operand()?, self.operand()?),
            10 => ToBools(self.mask()?),
            11 => ToBitmask(self.operand()?),
            12 => FromArray(self.operand()?),
            13 => ToArray(self.operand()?),
            14 => Reinterpret(self.operand()?),
            15 => MaskedLoad(self.mask()?, self.operand()?, self.operand()?),
            16 => Gather(self.mask()?, self.operand()?, self.operand()?),
            17 => MaskedStore(self.mask()?, self.operand()?, self.operand()?),
            18 => Scatter(self.mask()?, self.operand()?, self.operand()?),
            19 => Sha256Rounds(self.operand()?, self.operand()?),
            20 => Sha256Schedule(self.operand()?),
            other => return wrong("a vector operation", other),
        })
    }

    fn statement(&mut self) -> Result<Statement> {
        Ok(match self.input.byte()? {
            0 => Statement::Assign(self.u32()?, self.rvalue()?),
            1 => Statement::Store(self.place()?, self.operand()?),
            2 => Statement::Vector(self.u32()?, self.vector()?),
            3 => {
                let local = self.u32()?;
                let op = match self.input.byte()? {
                    0 => BulkOp::CopyBytes,
                    1 => BulkOp::CopyNonoverlapping,
                    2 => BulkOp::FillBytes,
                    3 => BulkOp::CompareBytes,
                    other => return wrong("a bulk operation", other),
                };
                Statement::Bulk(local, op, self.operands()?)
            }
            4 => Statement::Call(self.u32()?, self.function_ref()?, self.operands()?),
            5 => Statement::ReadConstant(self.u32()?, self.generic()?, self.id()?, self.u32()?),
            6 => Statement::WithStorage(self.u32()?, self.ty()?, self.body()?),
            7 => Statement::WithWitness(Rc::new(WithWitness {
                table: self.operand()?,
                of_trait: self.id()?,
                terms: self.terms()?,
                variables: self.types()?,
                body: self.body()?,
            })),
            8 => Statement::Cond(self.operand()?, self.body()?, self.body()?),
            9 => {
                let of = self.operand()?;
                let arms = self.list(|it| Ok((it.list(|it| it.input.u128())?, it.body()?)))?;
                Statement::Switch(of, arms, self.body()?)
            }
            10 => Statement::Block(self.body()?),
            11 => Statement::Loop(self.body()?),
            12 => Statement::Exit(self.u32()?),
            13 => Statement::Return(self.operand()?),
            14 => Statement::Label(self.u32()?),
            15 => Statement::Abort(match self.input.byte()? {
                0 => AbortKind::User,
                1 => AbortKind::StackOverflow,
                2 => AbortKind::HeapOverflow,
                3 => AbortKind::TypeOverflow,
                4 => AbortKind::TableOverflow,
                other => return wrong("an abort's kind", other),
            }),
            16 => Statement::Unreachable,
            other => return wrong("a statement", other),
        })
    }

    fn body(&mut self) -> Result<Body> {
        self.list(|it| it.statement())
    }

    fn function(&mut self) -> Result<Function> {
        Ok(Function {
            generics: self.generics()?,
            parameters: self.types()?,
            result: self.ty()?,
            variables: self.types()?,
            resumes: match self.input.byte()? {
                0 => None,
                1 => Some(Resume { tag: self.place()?, local: self.u32()?, label_count: self.u32()? }),
                other => return wrong("an entry", other),
            },
            body: self.body()?,
        })
    }

    fn type_definition(&mut self) -> Result<TypeDefinition> {
        Ok(TypeDefinition {
            generics: self.generics()?,
            variants: self.list(|it| it.types())?,
            repr: Repr {
                orders: self.list(|it| it.indices())?,
                discriminants: self.list(|it| it.input.i64())?,
                tag: self.option(|it| it.int_type())?,
                align: self.input.u64()?,
                valid: self.option(|it| Ok((u128::from(it.input.u64()?), u128::from(it.input.u64()?))))?,
            },
            hides_niche: self.input.flag()?,
        })
    }

    fn impl_of(&mut self) -> Result<Impl> {
        Ok(Impl {
            of_trait: self.id()?,
            generics: self.generics()?,
            parts: self.indices()?,
            constants: self.list(|it| {
                Ok(match it.input.byte()? {
                    0 => ImplConstant::InStatic(it.id()?),
                    1 => ImplConstant::Forwarded(it.u32()?, it.id()?, it.u32()?),
                    2 => ImplConstant::ConstParameter(it.u32()?),
                    other => return wrong("an impl's constant", other),
                })
            })?,
            methods: self.list(|it| Ok((it.id()?, it.indices()?)))?,
        })
    }

    /// The fields of an aggregate. A list that counts none but has bytes is of those, as `u8`s.
    fn constants(&mut self) -> Result<Vec<Constant>> {
        let (count, input) = self.input.raw_list()?;
        if count == 0 {
            let byte = |it: &u8| Constant::Scalar(Ty::Int(IntTy::unsigned(8)), u128::from(*it));
            return Ok(input.bytes.iter().map(byte).collect());
        }
        let mut inner = Decoder { program: self.program, input };
        // Any bytes after the last one aren't part of the list.
        (0..count).map(|_| inner.constant()).collect()
    }

    fn constant(&mut self) -> Result<Constant> {
        Ok(match self.input.byte()? {
            0 => Constant::Scalar(self.ty()?, self.input.u128()?),
            1 => Constant::Aggregate(self.ty()?, self.u32()?, self.constants()?),
            2 => Constant::Function(self.id()?, self.indices()?),
            3 => Constant::Table(self.u32()?),
            4 => Constant::Static(self.id()?, self.input.u64()?),
            5 => {
                let (ty, count) = (self.ty()?, self.input.u64()?);
                let mut of = self.list(|it| it.constant())?;
                match of.pop() {
                    Some(of) => Constant::Repeat(ty, count, Box::new(of)),
                    None => return Err("a repeat of nothing".into()),
                }
            }
            other => return wrong("a constant", other),
        })
    }

    fn declaration(&mut self) -> Result<Declaration> {
        Ok(match self.input.byte()? {
            0 => Declaration::Type(self.type_definition()?),
            1 => Declaration::Impl(self.impl_of()?),
            2 => Declaration::ThreadLocal(ThreadLocal { terms: self.terms()?, ty: self.ty()? }),
            3 => {
                self.id()?;
                Declaration::Static(Static {
                    terms: self.terms()?,
                    ty: self.ty()?,
                    initial: self.constant()?,
                    writable: self.input.flag()?,
                })
            }
            other => return wrong("a declaration", other),
        })
    }
}

enum Projection {
    Field(u32, u32),
    Element(Operand),
    Further(Operand),
    Unaligned,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with<T>(bytes: &[u8], read: impl FnOnce(&mut Decoder) -> Result<T>) -> Result<T> {
        let mut program = Program::default();
        let mut decoder = Decoder { program: &mut program, input: Reader { bytes } };
        let it = read(&mut decoder)?;
        decoder.input.end().map(|()| it)
    }

    #[test]
    fn numbers_are_short_when_small() {
        assert_eq!(with(&[7], |it| it.u32()), Ok(7));
        assert_eq!(with(&[255, 0, 1, 0, 0], |it| it.u32()), Ok(256));
        assert_eq!(with(&[0, 9], |it| it.input.u128()), Ok(9));
        assert_eq!(with(&[1, 1, 0, 0, 0, 0, 0, 0, 1], |it| it.input.u128()), Ok((1 << 56) + 1));
        assert_eq!(with(&[1, 4, 0, 0, 0, 0, 0, 0, 0], |it| it.input.i64()), Ok(-5));
        assert!(with(&[255, 0], |it| it.u32()).is_err());
    }

    #[test]
    fn lists_have_their_count_and_size() {
        assert_eq!(with(&[0], |it| it.indices()), Ok(vec![]));
        assert_eq!(with(&[3, 2, 0, 0, 0, 5, 6], |it| it.indices()), Ok(vec![5, 6]));
        assert!(with(&[3, 3, 0, 0, 0, 5, 6, 7], |it| it.indices()).is_err(), "a byte is left");
        let text = with(&[1, 2, 0, 0, 0, b'h', b'i'], |it| it.constants()).unwrap();
        assert!(matches!(text[..], [Constant::Scalar(_, 104), Constant::Scalar(_, 105)]));
    }
}
