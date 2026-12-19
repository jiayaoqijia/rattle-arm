// SPDX-License-Identifier: GPL-3.0-only

//! MIR's syntax, as in `logic/semantics/language/src/Syntax.antt`.

use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

/// An item's id. The front end's are numbers of up to 256 bits, so they are interned.
pub type Id = u32;
pub type Local = u32;
pub type Index = u32;

/// The id of the static that holds the program's inputs.
pub const INPUT_BOUNDS: &str = "2001";

#[derive(Default)]
pub struct Ids {
    numbers: HashMap<String, Id>,
    names: Vec<String>,
}

impl Ids {
    pub fn intern(&mut self, number: &str) -> Id {
        if let Some(&id) = self.numbers.get(number) {
            return id;
        }
        let id = self.names.len() as Id;
        self.numbers.insert(number.to_owned(), id);
        self.names.push(number.to_owned());
        id
    }

    pub fn name(&self, id: Id) -> &str {
        &self.names[id as usize]
    }

    pub fn all(&self) -> std::ops::Range<Id> {
        0..self.names.len() as Id
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct IntTy {
    pub bits: u32,
    pub signed: bool,
}

impl IntTy {
    pub const fn unsigned(bits: u32) -> IntTy {
        IntTy { bits, signed: false }
    }

    pub const fn signed(bits: u32) -> IntTy {
        IntTy { bits, signed: true }
    }

    /// The largest value, as bits.
    pub fn max(self) -> u128 {
        let all = u128::MAX >> (128 - self.bits);
        if self.signed { all >> 1 } else { all }
    }
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Ty {
    Unit,
    Bool,
    Usize,
    Isize,
    RawPointer,
    NonNull,
    Int(IntTy),
    /// With its size in bits.
    Float(u32),
    MaybeNan(u32),
    Array(Box<Ty>, u64),
    Simd(Box<Ty>, u64),
    Named(Id),
    MaybeUninit(Box<Ty>),
    Generic(Index),
}

#[derive(Clone, Debug)]
pub enum Term {
    Type(Ty),
    Named(Id, Vec<Index>),
    Const(u128),
    Array(Index, Index),
    Simd(Index, Index),
    Impl(Id, Vec<Index>),
    Part(Index, u32),
    Apply(Index, Vec<Index>),
}

#[derive(Clone, Debug, Default)]
pub struct Generics {
    pub parameter_count: u32,
    pub terms: Vec<Term>,
}

#[derive(Clone, Debug)]
pub enum Operand {
    Copy(Local),
    Constant(Ty, u128),
}

#[derive(Clone, Debug)]
pub enum Place {
    Deref(Operand, Ty),
    Field(Box<Place>, u32, u32),
    Element(Box<Place>, Operand),
    Further(Box<Place>, Operand),
    Unaligned(Box<Place>),
}

#[derive(Clone, Debug)]
pub enum GenericArg {
    Known(Index),
    FromTable(Operand),
    TablePart(Operand, u32),
}

#[derive(Clone, Debug)]
pub enum FunctionRef {
    Function(Id, Vec<GenericArg>),
    Method(GenericArg, Id, u32, Vec<GenericArg>),
    Indirect(Operand),
    IndirectC(Operand),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Strict,
    Wrapping,
    Saturating,
    AnyNan,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Rounding {
    TowardZero,
    TowardNegative,
    TowardPositive,
    TiesAway,
    TiesEven,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UnaryOp {
    Neg,
    Not,
    Abs(Mode),
    LeadingZeros,
    TrailingZeros,
    CountOnes,
    SwapBytes,
    ReverseBits,
    IsNan,
    Canonical,
    Sqrt,
    ToWhole(Rounding),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BinaryOp {
    Add(Mode),
    Sub(Mode),
    Mul(Mode),
    Div(Mode),
    Rem(Mode),
    Min,
    Max,
    Minimum,
    Maximum,
    CopySign,
    BitAnd,
    BitOr,
    BitXor,
    BitNand,
    Shl(Mode),
    Shr(Mode),
    RotateLeft,
    RotateRight,
    BitDeposit,
    BitExtract,
    CarrylessMul,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    ThreeWay,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WideOp {
    OverflowingAdd,
    OverflowingSub,
    OverflowingMul,
    WideningMul,
    WideningCarrylessMul,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BulkOp {
    CopyBytes,
    CopyNonoverlapping,
    FillBytes,
    CompareBytes,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ordering {
    AcquireRelease,
    SeqCst,
}

#[derive(Clone, Debug)]
pub enum Intrinsic {
    Wide(WideOp, Ty),
    FunnelShl,
    FunnelShr,
    Select(Ty),
    Repeat(Ty),
    BlackBox(Ty),
    Transmute(Ty, Ty),
    Prefetch,
    SpinLoop,
    Offset,
    Distance,
    Addr,
    WithAddr,
    ExposeProvenance,
    WithExposedProvenance,
    MapPages,
    UnmapPages,
    RemapPages,
    AtomicLoad(Ordering, Ty),
    AtomicStore(Ordering, Ty),
    Swap(Ordering, Ty),
    CompareExchange(Ordering, Ty),
    Fetch(BinaryOp, Ordering, Ty),
    Fence,
    Spawn,
    Wait,
    Wake,
    SystemCall(String),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CastKind {
    Exact,
    Truncating,
    Saturating,
    Rounding,
    Bits,
}

#[derive(Clone, Debug)]
pub enum Rvalue {
    Operand(Operand),
    Unary(UnaryOp, Ty, Operand),
    Binary(BinaryOp, Ty, Operand, Operand),
    MulAdd(Ty, Operand, Operand, Operand),
    Cast(CastKind, Ty, Ty, Operand),
    ChooseBits(u32, Operand),
    Construct(Ty, u32, Vec<Operand>),
    Extract(Operand, u32, u32),
    VariantOf(Operand),
    Load(Place),
    AddressOf(Place),
    VariantAt(Place),
    SizeOf(Ty),
    AlignOf(Ty),
    SizeFrom(GenericArg),
    AlignFrom(GenericArg),
    ConstValue(Index),
    IsSame(GenericArg, GenericArg),
    FunctionPointer(FunctionRef),
    CFunctionPointer(Id),
    TablePointer(Index),
    StaticPointer(Id),
    ThreadLocalPointer(Id),
    Intrinsic(Intrinsic, Vec<Operand>),
}

#[derive(Clone, Debug)]
pub enum Mask {
    TrueLanes(Operand),
    TopBits(Operand),
    SetBits(Operand),
    FirstLanes(Operand),
}

#[derive(Clone, Debug)]
pub enum VectorOp {
    EachLane(Rvalue),
    AllOnesIf(Rvalue),
    LaneIndices,
    Select(Mask, Operand, Operand),
    Fold(BinaryOp, Operand, Operand),
    GetLane(Operand, Operand),
    SetLane(Operand, Operand, Operand),
    Shuffle(Operand, Operand, Vec<u64>),
    ShuffleBy(Operand, Operand, Operand),
    Swizzle(Option<u64>, Operand, Operand),
    ToBools(Mask),
    ToBitmask(Operand),
    FromArray(Operand),
    ToArray(Operand),
    Reinterpret(Operand),
    MaskedLoad(Mask, Operand, Operand),
    Gather(Mask, Operand, Operand),
    MaskedStore(Mask, Operand, Operand),
    Scatter(Mask, Operand, Operand),
    Sha256Rounds(Operand, Operand),
    Sha256Schedule(Operand),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AbortKind {
    User,
    StackOverflow,
    HeapOverflow,
    TypeOverflow,
    TableOverflow,
}

pub type Body = Vec<Statement>;

#[derive(Clone, Debug)]
pub enum Statement {
    Assign(Local, Rvalue),
    Store(Place, Operand),
    Vector(Local, VectorOp),
    Bulk(Local, BulkOp, Vec<Operand>),
    Call(Local, FunctionRef, Vec<Operand>),
    ReadConstant(Local, GenericArg, Id, u32),
    WithStorage(Local, Ty, Body),
    WithWitness(Rc<WithWitness>),
    Cond(Operand, Body, Body),
    Switch(Operand, Vec<(Vec<u128>, Body)>, Body),
    Block(Body),
    Loop(Body),
    Exit(u32),
    Return(Operand),
    Label(u32),
    Abort(AbortKind),
    Unreachable,
}

#[derive(Debug)]
pub struct WithWitness {
    pub table: Operand,
    pub of_trait: Id,
    pub terms: Vec<Term>,
    pub variables: Vec<Ty>,
    pub body: Body,
}

#[derive(Debug)]
pub struct Function {
    pub generics: Generics,
    pub parameters: Vec<Ty>,
    pub result: Ty,
    pub variables: Vec<Ty>,
    /// How a coroutine goes on. Others start at the start.
    pub resumes: Option<Resume>,
    pub body: Body,
}

/// A coroutine loads its tag to a local, and goes to the label with that number.
#[derive(Debug)]
pub struct Resume {
    pub tag: Place,
    pub local: Local,
    pub label_count: u32,
}

#[derive(Debug)]
pub struct Repr {
    pub orders: Vec<Vec<u32>>,
    pub discriminants: Vec<i128>,
    pub tag: Option<IntTy>,
    pub align: u64,
    pub valid: Option<(u128, u128)>,
}

#[derive(Debug)]
pub struct TypeDefinition {
    pub generics: Generics,
    pub variants: Vec<Vec<Ty>>,
    pub repr: Repr,
    pub hides_niche: bool,
}

#[derive(Debug)]
pub enum ImplConstant {
    InStatic(Id),
    Forwarded(Index, Id, u32),
    ConstParameter(Index),
}

#[derive(Debug)]
pub struct Impl {
    pub of_trait: Id,
    pub generics: Generics,
    pub parts: Vec<Index>,
    pub constants: Vec<ImplConstant>,
    pub methods: Vec<(Id, Vec<Index>)>,
}

#[derive(Debug)]
pub struct ThreadLocal {
    pub terms: Vec<Term>,
    pub ty: Ty,
}

#[derive(Debug)]
pub enum Constant {
    Scalar(Ty, u128),
    Aggregate(Ty, u32, Vec<Constant>),
    Repeat(Ty, u64, Box<Constant>),
    Function(Id, Vec<Index>),
    Table(Index),
    Static(Id, u64),
}

#[derive(Debug)]
pub struct Static {
    pub terms: Vec<Term>,
    pub ty: Ty,
    pub initial: Constant,
    pub writable: bool,
}

/// How a function of ours and C's code meet. `compiler/backend/abi/ffi/foreign/src/crossing.rt` has the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Import,
    /// An import that calls a shim. A pointer to it is an ordinary `fn`.
    ShimImport,
    /// It calls its first argument.
    CallOfPointer,
    /// An `extern "C" fn`.
    Entry,
    /// The library's function that drops a thread's locals.
    ThreadEnd,
}

#[derive(Debug)]
pub struct Crossing {
    pub role: Role,
    /// The name that C has for an import or an export.
    pub symbol: Option<String>,
    /// What our code calls for an import. It has no MIR.
    pub adapter: Id,
}

/// The code that a call of an adapter runs.
#[derive(Debug, Clone)]
pub enum Foreign {
    Symbol(String),
    FirstArgument,
}

/// All of a program's definitions.
#[derive(Default)]
pub struct Program {
    pub ids: Ids,
    pub types: HashMap<Id, Rc<TypeDefinition>>,
    pub impls: HashMap<Id, Rc<Impl>>,
    pub functions: HashMap<Id, Rc<Function>>,
    pub statics: HashMap<Id, Rc<Static>>,
    pub thread_locals: HashMap<Id, Rc<ThreadLocal>>,
    /// Each extern item, and the item that has its code.
    pub definers: HashMap<Id, Id>,
    /// What an item is called, where that is known.
    pub paths: HashMap<Id, String>,
    /// Why an item has no code, where that is known.
    pub skipped: HashMap<Id, String>,
    /// The functions that C's code can call or that call it.
    pub crossings: BTreeMap<Id, Crossing>,
    /// The functions that aren't Rattle's.
    pub foreign: HashMap<Id, Foreign>,
    /// An `extern "C" fn` pointer is the address of one of these statics, and stands for this function.
    pub c_pointers: HashMap<Id, Id>,
    pub max_type_depth: u32,
}

impl Constant {
    fn add_pointers<'a>(&'a self, out: &mut Vec<&'a Constant>) {
        match self {
            Constant::Scalar(..) => {}
            Constant::Aggregate(_, _, fields) => fields.iter().for_each(|it| it.add_pointers(out)),
            // An array of several has that many, so it is told apart from one pointer.
            Constant::Repeat(_, count, of) => (0..(*count).min(2)).for_each(|_| of.add_pointers(out)),
            Constant::Function(..) | Constant::Table(_) | Constant::Static(..) => out.push(self),
        }
    }
}

impl Program {
    /// Finds what stands for C's pointers, once all files are read.
    ///
    /// Source can make no other ordinary pointer to an `extern "C" fn`, so that is how they are told apart.
    pub fn find_c_pointers(&mut self) {
        for it in self.crossings.values() {
            let foreign = match (it.role, &it.symbol) {
                (Role::Import | Role::ShimImport, Some(symbol)) => Foreign::Symbol(symbol.clone()),
                (Role::CallOfPointer, _) => Foreign::FirstArgument,
                _ => continue,
            };
            self.foreign.insert(it.adapter, foreign);
        }
        for (id, it) in &self.statics {
            let mut pointers = Vec::new();
            it.initial.add_pointers(&mut pointers);
            if let [Constant::Function(function, _)] = pointers[..]
                && self.crossings.get(function).is_some_and(|it| matches!(it.role, Role::Import | Role::Entry))
            {
                self.c_pointers.insert(*id, *function);
            }
        }
    }
}
