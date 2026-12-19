// SPDX-License-Identifier: GPL-3.0-only

//! Reads values as `antt nf --whole` prints them, and MIR among those.

use crate::mir::*;
use std::rc::Rc;

/// A printed value, before it is known to be of any type.
#[derive(Debug)]
pub enum Tree<'a> {
    /// A constructor with its arguments, without the modules before its name.
    Apply(&'a str, Vec<Tree<'a>>),
    Number(&'a str),
    Text(String),
    List(Vec<Tree<'a>>),
    Tuple(Vec<Tree<'a>>),
    Record(Vec<(&'a str, Tree<'a>)>),
}

pub type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Token<'a> {
    Word(&'a str),
    Text(&'a str),
    Sign(char),
    End,
}

struct Reader<'a> {
    text: &'a str,
    at: usize,
    next: Token<'a>,
    start: usize,
}

const SIGNS: &str = "()[]{};,=∷⨾";

impl<'a> Reader<'a> {
    fn new(text: &'a str) -> Result<Reader<'a>> {
        let mut it = Reader { text, at: 0, next: Token::End, start: 0 };
        it.step()?;
        Ok(it)
    }

    fn step(&mut self) -> Result<Token<'a>> {
        let last = self.next;
        let rest = &self.text[self.at..];
        let rest = rest.trim_start();
        self.start = self.text.len() - rest.len();
        let Some(first) = rest.chars().next() else {
            self.next = Token::End;
            self.at = self.text.len();
            return Ok(last);
        };
        let length = if first == '"' {
            let mut escaped = false;
            let end = rest[1..].bytes().position(|byte| {
                let ends = byte == b'"' && !escaped;
                escaped = byte == b'\\' && !escaped;
                ends
            });
            let end = end.ok_or_else(|| self.error("a string that doesn't end"))?;
            self.next = Token::Text(&rest[1..end + 1]);
            end + 2
        } else if SIGNS.contains(first) {
            self.next = Token::Sign(first);
            first.len_utf8()
        } else {
            let end = rest.find(|c: char| c.is_whitespace() || c == '"' || SIGNS.contains(c));
            let word = &rest[..end.unwrap_or(rest.len())];
            self.next = Token::Word(word);
            word.len()
        };
        self.at = self.start + length;
        Ok(last)
    }

    fn error(&self, what: &str) -> String {
        let near: String = self.text[self.start..].chars().take(60).collect();
        format!("{what}, at byte {}: {near}", self.start)
    }

    fn expect(&mut self, sign: char) -> Result<()> {
        if self.next != Token::Sign(sign) {
            return Err(self.error(&format!("expected `{sign}`")));
        }
        self.step()?;
        Ok(())
    }

    fn starts_argument(&self) -> bool {
        matches!(self.next, Token::Word(_) | Token::Text(_) | Token::Sign('(' | '[' | '{'))
    }

    /// Skips an implicit argument.
    fn skip_braces(&mut self) -> Result<()> {
        let mut depth = 0;
        loop {
            match self.step()? {
                Token::Sign('{') => depth += 1,
                Token::Sign('}') => depth -= 1,
                Token::End => return Err(self.error("a `{` that isn't closed")),
                _ => {}
            }
            if depth == 0 {
                return Ok(());
            }
        }
    }

    fn atom(&mut self) -> Result<Tree<'a>> {
        match self.step()? {
            Token::Text(it) => Ok(Tree::Text(unescaped(it))),
            Token::Word("record") => {
                self.expect('{')?;
                let mut fields = Vec::new();
                while self.next != Token::Sign('}') {
                    let Token::Word(name) = self.step()? else {
                        return Err(self.error("expected a field's name"));
                    };
                    self.expect('=')?;
                    fields.push((name, self.value()?));
                    if self.next == Token::Sign(';') {
                        self.step()?;
                    }
                }
                self.step()?;
                Ok(Tree::Record(fields))
            }
            Token::Word(it) if it.starts_with(|c: char| c.is_ascii_digit()) => Ok(Tree::Number(it)),
            Token::Word(it) => {
                let name = it.rsplit('.').next().unwrap_or(it);
                Ok(Tree::Apply(name, Vec::new()))
            }
            Token::Sign('[') => {
                let items = self.items(']')?;
                Ok(Tree::List(items))
            }
            Token::Sign('(') => {
                let mut items = self.items(')')?;
                if items.len() == 1 { Ok(items.remove(0)) } else { Ok(Tree::Tuple(items)) }
            }
            _ => Err(self.error("expected a value")),
        }
    }

    fn items(&mut self, close: char) -> Result<Vec<Tree<'a>>> {
        let mut items = Vec::new();
        while self.next != Token::Sign(close) {
            items.push(self.value()?);
            if self.next != Token::Sign(',') {
                break;
            }
            self.step()?;
        }
        self.expect(close)?;
        Ok(items)
    }

    fn application(&mut self) -> Result<Tree<'a>> {
        let is_head = matches!(self.next, Token::Word(it) if it != "record" && !it.starts_with(|c: char| c.is_ascii_digit()));
        let mut head = self.atom()?;
        while self.starts_argument() {
            if self.next == Token::Sign('{') {
                self.skip_braces()?;
                continue;
            }
            let argument = self.atom()?;
            match &mut head {
                Tree::Apply(_, arguments) if is_head => arguments.push(argument),
                _ => return Err(self.error("an argument of something that isn't a constructor")),
            }
        }
        Ok(head)
    }

    /// A value, with the infix `∷` and `⨾`. Long lists and bodies are read without recursion.
    fn value(&mut self) -> Result<Tree<'a>> {
        let first = self.application()?;
        let Token::Sign(sign @ ('∷' | '⨾')) = self.next else { return Ok(first) };
        let mut items = vec![first];
        while self.next == Token::Sign(sign) {
            self.step()?;
            items.push(self.application()?);
        }
        let last = items.pop();
        match (sign, last) {
            ('∷', Some(Tree::List(rest))) => {
                items.extend(rest);
                Ok(Tree::List(items))
            }
            ('⨾', Some(last)) => {
                let join = |rest, first| Tree::Apply("seq", vec![first, rest]);
                Ok(items.into_iter().rev().fold(last, join))
            }
            _ => Err(self.error("a list whose end isn't one")),
        }
    }
}

fn unescaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text.chars();
    while let Some(c) = rest.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match rest.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('0') => out.push('\0'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// Reads a module that holds one value, or just the value.
pub fn parse(text: &str) -> Result<Tree<'_>> {
    let from = if text.starts_with("record") || text.starts_with('[') {
        0
    } else {
        text.find("\nvalue = ").map_or(0, |at| at + "\nvalue = ".len())
    };
    let mut reader = Reader::new(&text[from..])?;
    let it = reader.value()?;
    if reader.next != Token::End {
        return Err(reader.error("more than one value"));
    }
    Ok(it)
}

fn wrong<T>(wanted: &str, it: &Tree) -> Result<T> {
    let mut shown = format!("{it:?}");
    if let Some((at, _)) = shown.char_indices().nth(200) {
        shown.truncate(at);
    }
    Err(format!("expected {wanted}, but found {shown}"))
}

impl<'a> Tree<'a> {
    pub fn items(&self) -> Result<&[Tree<'a>]> {
        match self {
            Tree::List(items) => Ok(items),
            _ => wrong("a list", self),
        }
    }

    pub fn each<T>(&self, mut read: impl FnMut(&Tree<'a>) -> Result<T>) -> Result<Vec<T>> {
        self.items()?.iter().map(&mut read).collect()
    }

    pub fn pair(&self) -> Result<(&Tree<'a>, &Tree<'a>)> {
        match self {
            Tree::Tuple(items) if items.len() == 2 => Ok((&items[0], &items[1])),
            _ => wrong("a pair", self),
        }
    }

    pub fn field(&self, name: &str) -> Result<&Tree<'a>> {
        match self {
            Tree::Record(fields) => match fields.iter().find(|it| it.0 == name) {
                Some(it) => Ok(&it.1),
                None => wrong(&format!("a field `{name}`"), self),
            },
            _ => wrong("a record", self),
        }
    }

    pub fn number(&self) -> Result<&'a str> {
        match self {
            Tree::Number(digits) => Ok(digits),
            Tree::Apply("zero", rest) if rest.is_empty() => Ok("0"),
            _ => wrong("a number", self),
        }
    }

    pub fn small<T: std::str::FromStr>(&self) -> Result<T> {
        self.number()?.parse().or_else(|_| wrong("a smaller number", self))
    }

    /// A list of a text's bytes.
    pub fn bytes(&self) -> Result<String> {
        let bytes = self.each(|it| it.small::<u8>())?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn head(&self) -> Result<(&'a str, &[Tree<'a>])> {
        match self {
            Tree::Apply(name, arguments) => Ok((name, arguments)),
            _ => wrong("a constructor", self),
        }
    }

    fn is(&self, name: &str) -> bool {
        matches!(self, Tree::Apply(it, rest) if *it == name && rest.is_empty())
    }

    fn option(&self) -> Result<Option<&Tree<'a>>> {
        match self.head()? {
            ("none", []) => Ok(None),
            ("some", [it]) => Ok(Some(it)),
            _ => wrong("an option", self),
        }
    }

    fn flag(&self) -> Result<bool> {
        if self.is("true") {
            Ok(true)
        } else if self.is("false") {
            Ok(false)
        } else {
            wrong("a boolean", self)
        }
    }
}

fn int_type(it: &Tree) -> Result<IntTy> {
    let (name, _) = it.head()?;
    let bits = name.get(1..).and_then(|it| it.parse().ok());
    match (name.as_bytes().first(), bits) {
        (Some(b'u'), Some(bits)) => Ok(IntTy::unsigned(bits)),
        (Some(b'i'), Some(bits)) => Ok(IntTy::signed(bits)),
        _ => wrong("an integer type", it),
    }
}

fn format(it: &Tree) -> Result<u32> {
    match it.head()?.0 {
        "binary32" => Ok(32),
        "binary64" => Ok(64),
        _ => wrong("a float's format", it),
    }
}

fn mode(it: &Tree) -> Result<Mode> {
    match it.head()?.0 {
        "strict" => Ok(Mode::Strict),
        "wrapping" => Ok(Mode::Wrapping),
        "saturating" => Ok(Mode::Saturating),
        "any_nan" => Ok(Mode::AnyNan),
        _ => wrong("a mode", it),
    }
}

fn ordering(it: &Tree) -> Result<Ordering> {
    match it.head()?.0 {
        "acquire_release" => Ok(Ordering::AcquireRelease),
        "seq_cst" => Ok(Ordering::SeqCst),
        _ => wrong("an ordering", it),
    }
}

/// `ℤ`'s constructors are `pos n` and `negsuc n`, for -(n + 1).
fn integer(it: &Tree) -> Result<i128> {
    match it.head()? {
        ("pos", [n]) => n.small(),
        ("negsuc", [n]) => Ok(-1 - n.small::<i128>()?),
        _ => wrong("an integer", it),
    }
}

/// Reads MIR, and interns its ids.
pub struct Decoder<'p> {
    pub program: &'p mut Program,
}

impl Decoder<'_> {
    pub fn id(&mut self, it: &Tree) -> Result<Id> {
        Ok(self.program.ids.intern(it.number()?))
    }

    fn indices(&mut self, it: &Tree) -> Result<Vec<Index>> {
        it.each(Tree::small)
    }

    fn ty(&mut self, it: &Tree) -> Result<Ty> {
        Ok(match it.head()? {
            ("unit", []) => Ty::Unit,
            ("bool", []) => Ty::Bool,
            ("usize", []) => Ty::Usize,
            ("isize", []) => Ty::Isize,
            ("raw_pointer", []) => Ty::RawPointer,
            ("non_null", []) => Ty::NonNull,
            ("int", [of]) => Ty::Int(int_type(of)?),
            ("float", [of]) => Ty::Float(format(of)?),
            ("maybe_nan", [of]) => Ty::MaybeNan(format(of)?),
            ("array", [of, count]) => Ty::Array(Box::new(self.ty(of)?), count.small()?),
            ("simd", [of, count]) => Ty::Simd(Box::new(self.ty(of)?), count.small()?),
            ("named", [id]) => Ty::Named(self.id(id)?),
            ("maybe_uninit", [of]) => Ty::MaybeUninit(Box::new(self.ty(of)?)),
            ("generic", [index]) => Ty::Generic(index.small()?),
            _ => return wrong("a type", it),
        })
    }

    fn types(&mut self, it: &Tree) -> Result<Vec<Ty>> {
        it.each(|it| self.ty(it))
    }

    fn term(&mut self, it: &Tree) -> Result<Term> {
        Ok(match it.head()? {
            ("type_term", [ty]) => Term::Type(self.ty(ty)?),
            ("named_term", [id, arguments]) => Term::Named(self.id(id)?, self.indices(arguments)?),
            ("const_term", [n]) => Term::Const(n.small()?),
            ("array_term", [of, count]) => Term::Array(of.small()?, count.small()?),
            ("simd_term", [of, count]) => Term::Simd(of.small()?, count.small()?),
            ("impl_term", [id, arguments]) => Term::Impl(self.id(id)?, self.indices(arguments)?),
            ("part_term", [witness, index]) => Term::Part(witness.small()?, index.small()?),
            ("apply_term", [witness, arguments]) => {
                Term::Apply(witness.small()?, self.indices(arguments)?)
            }
            _ => return wrong("a term", it),
        })
    }

    fn terms(&mut self, it: &Tree) -> Result<Vec<Term>> {
        it.each(|it| self.term(it))
    }

    fn generics(&mut self, it: &Tree) -> Result<Generics> {
        Ok(Generics {
            parameter_count: it.field("parameter_count")?.small()?,
            terms: self.terms(it.field("terms")?)?,
        })
    }

    fn operand(&mut self, it: &Tree) -> Result<Operand> {
        Ok(match it.head()? {
            ("copy", [local]) => Operand::Copy(local.small()?),
            ("constant", [ty, bits]) => Operand::Constant(self.ty(ty)?, bits.small()?),
            _ => return wrong("an operand", it),
        })
    }

    fn operands(&mut self, it: &Tree) -> Result<Vec<Operand>> {
        it.each(|it| self.operand(it))
    }

    fn place(&mut self, it: &Tree) -> Result<Place> {
        Ok(match it.head()? {
            ("deref", [pointer, ty]) => Place::Deref(self.operand(pointer)?, self.ty(ty)?),
            ("field_of", [of, variant, index]) => {
                Place::Field(Box::new(self.place(of)?), variant.small()?, index.small()?)
            }
            ("element_of", [of, index]) => {
                Place::Element(Box::new(self.place(of)?), self.operand(index)?)
            }
            ("further", [of, count]) => Place::Further(Box::new(self.place(of)?), self.operand(count)?),
            ("unaligned", [of]) => Place::Unaligned(Box::new(self.place(of)?)),
            _ => return wrong("a place", it),
        })
    }

    fn generic(&mut self, it: &Tree) -> Result<GenericArg> {
        Ok(match it.head()? {
            ("known", [index]) => GenericArg::Known(index.small()?),
            ("from_table", [pointer]) => GenericArg::FromTable(self.operand(pointer)?),
            ("table_part", [pointer, index]) => {
                GenericArg::TablePart(self.operand(pointer)?, index.small()?)
            }
            _ => return wrong("a generic argument", it),
        })
    }

    fn generic_list(&mut self, it: &Tree) -> Result<Vec<GenericArg>> {
        it.each(|it| self.generic(it))
    }

    fn function_ref(&mut self, it: &Tree) -> Result<FunctionRef> {
        Ok(match it.head()? {
            ("function", [id, arguments]) => {
                FunctionRef::Function(self.id(id)?, self.generic_list(arguments)?)
            }
            ("method", [witness, id, index, arguments]) => FunctionRef::Method(
                self.generic(witness)?,
                self.id(id)?,
                index.small()?,
                self.generic_list(arguments)?,
            ),
            ("indirect", [pointer]) => FunctionRef::Indirect(self.operand(pointer)?),
            ("indirect_c", [pointer]) => FunctionRef::IndirectC(self.operand(pointer)?),
            _ => return wrong("a function", it),
        })
    }

    fn unary(&mut self, it: &Tree) -> Result<UnaryOp> {
        Ok(match it.head()? {
            ("neg", []) => UnaryOp::Neg,
            ("not", []) => UnaryOp::Not,
            ("abs", [of]) => UnaryOp::Abs(mode(of)?),
            ("leading_zeros", []) => UnaryOp::LeadingZeros,
            ("trailing_zeros", []) => UnaryOp::TrailingZeros,
            ("count_ones", []) => UnaryOp::CountOnes,
            ("swap_bytes", []) => UnaryOp::SwapBytes,
            ("reverse_bits", []) => UnaryOp::ReverseBits,
            ("is_nan", []) => UnaryOp::IsNan,
            ("canonical", []) => UnaryOp::Canonical,
            ("sqrt", [_]) => UnaryOp::Sqrt,
            ("to_whole", [_, rounding]) => UnaryOp::ToWhole(match rounding.head()?.0 {
                "toward_zero" => Rounding::TowardZero,
                "toward_negative" => Rounding::TowardNegative,
                "toward_positive" => Rounding::TowardPositive,
                "ties_away" => Rounding::TiesAway,
                "ties_even" => Rounding::TiesEven,
                _ => return wrong("a rounding", it),
            }),
            _ => return wrong("an operator", it),
        })
    }

    fn binary(&mut self, it: &Tree) -> Result<BinaryOp> {
        use BinaryOp::*;
        Ok(match it.head()? {
            ("add", [of]) => Add(mode(of)?),
            ("sub", [of]) => Sub(mode(of)?),
            ("mul", [of]) => Mul(mode(of)?),
            ("div", [of]) => Div(mode(of)?),
            ("rem", [of]) => Rem(mode(of)?),
            ("min", [_]) => Min,
            ("max", [_]) => Max,
            ("minimum", [_]) => Minimum,
            ("maximum", [_]) => Maximum,
            ("copy_sign", []) => CopySign,
            ("bit_and", []) => BitAnd,
            ("bit_or", []) => BitOr,
            ("bit_xor", []) => BitXor,
            ("bit_nand", []) => BitNand,
            ("shl", [of]) => Shl(mode(of)?),
            ("shr", [of]) => Shr(mode(of)?),
            ("rotate_left", []) => RotateLeft,
            ("rotate_right", []) => RotateRight,
            ("bit_deposit", []) => BitDeposit,
            ("bit_extract", []) => BitExtract,
            ("carryless_mul", []) => CarrylessMul,
            ("eq", []) => Eq,
            ("ne", []) => Ne,
            ("lt", []) => Lt,
            ("le", []) => Le,
            ("gt", []) => Gt,
            ("ge", []) => Ge,
            ("three_way", []) => ThreeWay,
            _ => return wrong("an operator", it),
        })
    }

    fn intrinsic(&mut self, it: &Tree) -> Result<Intrinsic> {
        use crate::mir::Intrinsic::*;
        Ok(match it.head()? {
            ("wide", [op, ty]) => {
                let op = match op.head()?.0 {
                    "overflowing_add" => WideOp::OverflowingAdd,
                    "overflowing_sub" => WideOp::OverflowingSub,
                    "overflowing_mul" => WideOp::OverflowingMul,
                    "widening_mul" => WideOp::WideningMul,
                    "widening_carryless_mul" => WideOp::WideningCarrylessMul,
                    _ => return wrong("a wide operator", op),
                };
                Wide(op, self.ty(ty)?)
            }
            ("funnel_shl", []) => FunnelShl,
            ("funnel_shr", []) => FunnelShr,
            ("select", [ty]) => Select(self.ty(ty)?),
            ("repeat", [ty]) => Repeat(self.ty(ty)?),
            ("black_box", [ty]) => BlackBox(self.ty(ty)?),
            ("transmute", [from, to]) => Transmute(self.ty(from)?, self.ty(to)?),
            ("prefetch", []) => Prefetch,
            ("spin_loop", []) => SpinLoop,
            ("offset", []) => Offset,
            ("distance", []) => Distance,
            ("addr", []) => Addr,
            ("with_addr", []) => WithAddr,
            ("expose_provenance", []) => ExposeProvenance,
            ("with_exposed_provenance", []) => WithExposedProvenance,
            ("map_pages", []) => MapPages,
            ("unmap_pages", []) => UnmapPages,
            ("remap_pages", []) => RemapPages,
            ("atomic_load", [order, ty]) => AtomicLoad(ordering(order)?, self.ty(ty)?),
            ("atomic_store", [order, ty]) => AtomicStore(ordering(order)?, self.ty(ty)?),
            ("swap", [order, ty]) => Swap(ordering(order)?, self.ty(ty)?),
            ("compare_exchange", [order, ty]) => CompareExchange(ordering(order)?, self.ty(ty)?),
            ("fetch", [op, order, ty]) => Fetch(self.binary(op)?, ordering(order)?, self.ty(ty)?),
            ("fence", []) => Fence,
            ("spawn", []) => Spawn,
            ("wait", []) => Wait,
            ("wake", []) => Wake,
            ("system_call", [Tree::Text(name)]) => SystemCall(name.clone()),
            _ => return wrong("an intrinsic", it),
        })
    }

    fn rvalue(&mut self, it: &Tree) -> Result<Rvalue> {
        let cast = |this: &mut Self, kind, from, to, of| {
            Ok(Rvalue::Cast(kind, this.ty(from)?, this.ty(to)?, this.operand(of)?))
        };
        Ok(match it.head()? {
            ("operand", [of]) => Rvalue::Operand(self.operand(of)?),
            ("unary", [op, ty, of]) => Rvalue::Unary(self.unary(op)?, self.ty(ty)?, self.operand(of)?),
            ("binary", [op, ty, a, b]) => {
                Rvalue::Binary(self.binary(op)?, self.ty(ty)?, self.operand(a)?, self.operand(b)?)
            }
            ("mul_add", [_, ty, a, b, c]) => {
                Rvalue::MulAdd(self.ty(ty)?, self.operand(a)?, self.operand(b)?, self.operand(c)?)
            }
            ("cast", [from, to, of]) => return cast(self, CastKind::Exact, from, to, of),
            ("truncating_cast", [from, to, of]) => return cast(self, CastKind::Truncating, from, to, of),
            ("saturating_cast", [from, to, of]) => return cast(self, CastKind::Saturating, from, to, of),
            ("bit_cast", [from, to, of]) => return cast(self, CastKind::Bits, from, to, of),
            ("rounding_cast", [_, from, to, of]) => return cast(self, CastKind::Rounding, from, to, of),
            ("choose_bits", [of, value]) => Rvalue::ChooseBits(format(of)?, self.operand(value)?),
            ("construct", [ty, variant, fields]) => {
                Rvalue::Construct(self.ty(ty)?, variant.small()?, self.operands(fields)?)
            }
            ("extract", [of, variant, index]) => {
                Rvalue::Extract(self.operand(of)?, variant.small()?, index.small()?)
            }
            ("variant_of", [of]) => Rvalue::VariantOf(self.operand(of)?),
            ("load", [place]) => Rvalue::Load(self.place(place)?),
            ("address_of", [place]) => Rvalue::AddressOf(self.place(place)?),
            ("variant_at", [place]) => Rvalue::VariantAt(self.place(place)?),
            ("size_of", [ty]) => Rvalue::SizeOf(self.ty(ty)?),
            ("align_of", [ty]) => Rvalue::AlignOf(self.ty(ty)?),
            ("size_from", [of]) => Rvalue::SizeFrom(self.generic(of)?),
            ("align_from", [of]) => Rvalue::AlignFrom(self.generic(of)?),
            ("const_value", [index]) => Rvalue::ConstValue(index.small()?),
            ("is_same", [a, b]) => Rvalue::IsSame(self.generic(a)?, self.generic(b)?),
            ("function_pointer", [of]) => Rvalue::FunctionPointer(self.function_ref(of)?),
            ("c_function_pointer", [id]) => Rvalue::CFunctionPointer(self.id(id)?),
            ("table_pointer", [index]) => Rvalue::TablePointer(index.small()?),
            ("static_pointer", [id]) => Rvalue::StaticPointer(self.id(id)?),
            ("thread_local_pointer", [id]) => Rvalue::ThreadLocalPointer(self.id(id)?),
            ("intrinsic", [op, of]) => Rvalue::Intrinsic(self.intrinsic(op)?, self.operands(of)?),
            _ => return wrong("an expression", it),
        })
    }

    fn mask(&mut self, it: &Tree) -> Result<Mask> {
        Ok(match it.head()? {
            ("true_lanes", [of]) => Mask::TrueLanes(self.operand(of)?),
            ("top_bits", [of]) => Mask::TopBits(self.operand(of)?),
            ("set_bits", [of]) => Mask::SetBits(self.operand(of)?),
            ("first_lanes", [of]) => Mask::FirstLanes(self.operand(of)?),
            _ => return wrong("a mask", it),
        })
    }

    fn vector(&mut self, it: &Tree) -> Result<VectorOp> {
        use VectorOp::*;
        Ok(match it.head()? {
            ("each_lane", [of]) => EachLane(self.rvalue(of)?),
            ("all_ones_if", [of]) => AllOnesIf(self.rvalue(of)?),
            ("lane_indices", []) => LaneIndices,
            ("select", [mask, a, b]) => Select(self.mask(mask)?, self.operand(a)?, self.operand(b)?),
            ("fold", [op, start, lanes]) => {
                Fold(self.binary(op)?, self.operand(start)?, self.operand(lanes)?)
            }
            ("get_lane", [lanes, index]) => GetLane(self.operand(lanes)?, self.operand(index)?),
            ("set_lane", [lanes, index, value]) => {
                SetLane(self.operand(lanes)?, self.operand(index)?, self.operand(value)?)
            }
            ("shuffle", [a, b, indices]) => {
                Shuffle(self.operand(a)?, self.operand(b)?, indices.each(Tree::small)?)
            }
            ("shuffle_by", [a, b, indices]) => {
                ShuffleBy(self.operand(a)?, self.operand(b)?, self.operand(indices)?)
            }
            ("swizzle", [block, table, indices]) => Swizzle(
                block.option()?.map(Tree::small).transpose()?,
                self.operand(table)?,
                self.operand(indices)?,
            ),
            ("to_bools", [mask]) => ToBools(self.mask(mask)?),
            ("to_bitmask", [of]) => ToBitmask(self.operand(of)?),
            ("from_array", [of]) => FromArray(self.operand(of)?),
            ("to_array", [of]) => ToArray(self.operand(of)?),
            ("reinterpret", [of]) => Reinterpret(self.operand(of)?),
            ("masked_load", [mask, a, b]) => {
                MaskedLoad(self.mask(mask)?, self.operand(a)?, self.operand(b)?)
            }
            ("gather", [mask, a, b]) => Gather(self.mask(mask)?, self.operand(a)?, self.operand(b)?),
            ("masked_store", [mask, a, b]) => {
                MaskedStore(self.mask(mask)?, self.operand(a)?, self.operand(b)?)
            }
            ("scatter", [mask, a, b]) => Scatter(self.mask(mask)?, self.operand(a)?, self.operand(b)?),
            ("sha256_rounds", [a, b]) => Sha256Rounds(self.operand(a)?, self.operand(b)?),
            ("sha256_schedule", [of]) => Sha256Schedule(self.operand(of)?),
            _ => return wrong("a vector operation", it),
        })
    }

    fn statement(&mut self, it: &Tree) -> Result<Statement> {
        Ok(match it.head()? {
            ("assign", [local, of]) => Statement::Assign(local.small()?, self.rvalue(of)?),
            ("store", [place, of]) => Statement::Store(self.place(place)?, self.operand(of)?),
            ("vector", [local, of]) => Statement::Vector(local.small()?, self.vector(of)?),
            ("bulk", [local, op, of]) => {
                let op = match op.head()?.0 {
                    "copy_bytes" => BulkOp::CopyBytes,
                    "copy_nonoverlapping" => BulkOp::CopyNonoverlapping,
                    "fill_bytes" => BulkOp::FillBytes,
                    "compare_bytes" => BulkOp::CompareBytes,
                    _ => return wrong("a bulk operation", op),
                };
                Statement::Bulk(local.small()?, op, self.operands(of)?)
            }
            ("call", [local, of, arguments]) => {
                Statement::Call(local.small()?, self.function_ref(of)?, self.operands(arguments)?)
            }
            ("read_constant", [local, witness, id, index]) => Statement::ReadConstant(
                local.small()?,
                self.generic(witness)?,
                self.id(id)?,
                index.small()?,
            ),
            ("with_storage", [local, ty, body]) => {
                Statement::WithStorage(local.small()?, self.ty(ty)?, self.body(body)?)
            }
            ("with_witness", [table, id, terms, variables, body]) => {
                Statement::WithWitness(Rc::new(WithWitness {
                    table: self.operand(table)?,
                    of_trait: self.id(id)?,
                    terms: self.terms(terms)?,
                    variables: self.types(variables)?,
                    body: self.body(body)?,
                }))
            }
            ("cond", [of, yes, no]) => {
                Statement::Cond(self.operand(of)?, self.body(yes)?, self.body(no)?)
            }
            ("switch", [of, arms]) => {
                let mut list = Vec::new();
                let mut arms = arms;
                loop {
                    match arms.head()? {
                        ("arm", [keys, body, rest]) => {
                            list.push((keys.each(Tree::small)?, self.body(body)?));
                            arms = rest;
                        }
                        ("otherwise", [body]) => {
                            break Statement::Switch(self.operand(of)?, list, self.body(body)?);
                        }
                        _ => return wrong("a switch's arms", arms),
                    }
                }
            }
            ("block", [body]) => Statement::Block(self.body(body)?),
            ("loop", [body]) => Statement::Loop(self.body(body)?),
            ("exit", [depth]) => Statement::Exit(depth.small()?),
            ("return", [of]) => Statement::Return(self.operand(of)?),
            ("label", [number]) => Statement::Label(number.small()?),
            ("abort", [kind]) => Statement::Abort(match kind.head()?.0 {
                "user_abort" => AbortKind::User,
                "stack_overflow" => AbortKind::StackOverflow,
                "heap_overflow" => AbortKind::HeapOverflow,
                "type_overflow" => AbortKind::TypeOverflow,
                "table_overflow" => AbortKind::TableOverflow,
                _ => return wrong("an abort's kind", kind),
            }),
            ("unreachable", []) => Statement::Unreachable,
            _ => return wrong("a statement", it),
        })
    }

    fn body(&mut self, it: &Tree) -> Result<Body> {
        let mut statements = Vec::new();
        let mut rest = it;
        loop {
            match rest.head()? {
                ("skip", []) => return Ok(statements),
                ("seq", [first, after]) => {
                    statements.push(self.statement(first)?);
                    rest = after;
                }
                _ => return wrong("a body", rest),
            }
        }
    }

    fn function(&mut self, it: &Tree) -> Result<Function> {
        Ok(Function {
            generics: self.generics(it.field("generics")?)?,
            parameters: self.types(it.field("parameters")?)?,
            result: self.ty(it.field("result")?)?,
            variables: self.types(it.field("variables")?)?,
            resumes: None,
            body: self.body(it.field("body")?)?,
        })
    }

    fn type_definition(&mut self, it: &Tree) -> Result<TypeDefinition> {
        let repr = it.field("repr")?;
        let valid = match repr.field("valid")?.option()? {
            Some(range) => {
                let (first, last) = range.pair()?;
                Some((first.small()?, last.small()?))
            }
            None => None,
        };
        Ok(TypeDefinition {
            generics: self.generics(it.field("generics")?)?,
            variants: it.field("variants")?.each(|it| self.types(it))?,
            repr: Repr {
                orders: repr.field("orders")?.each(|it| it.each(Tree::small))?,
                discriminants: repr.field("discriminants")?.each(integer)?,
                tag: repr.field("tag")?.option()?.map(int_type).transpose()?,
                align: repr.field("align")?.small()?,
                valid,
            },
            hides_niche: it.field("hides_niche")?.flag()?,
        })
    }

    fn impl_of(&mut self, it: &Tree) -> Result<Impl> {
        let constant = |this: &mut Self, it: &Tree| {
            Ok(match it.head()? {
                ("in_static", [id]) => ImplConstant::InStatic(this.id(id)?),
                ("forwarded", [parameter, id, index]) => {
                    ImplConstant::Forwarded(parameter.small()?, this.id(id)?, index.small()?)
                }
                ("const_parameter", [index]) => ImplConstant::ConstParameter(index.small()?),
                _ => return wrong("an impl's constant", it),
            })
        };
        Ok(Impl {
            of_trait: self.id(it.field("trait")?)?,
            generics: self.generics(it.field("generics")?)?,
            parts: self.indices(it.field("parts")?)?,
            constants: it.field("constants")?.each(|it| constant(self, it))?,
            methods: it.field("methods")?.each(|it| {
                let (id, own) = it.pair()?;
                Ok((self.id(id)?, self.indices(own)?))
            })?,
        })
    }

    fn constant(&mut self, it: &Tree) -> Result<Constant> {
        Ok(match it.head()? {
            ("scalar_constant", [ty, bits]) => Constant::Scalar(self.ty(ty)?, bits.small()?),
            ("aggregate_constant", [ty, variant, rest]) => {
                let mut fields = Vec::new();
                let mut rest = rest;
                loop {
                    match rest.head()? {
                        ("no_constants", []) => break,
                        ("next_constant", [first, after]) => {
                            fields.push(self.constant(first)?);
                            rest = after;
                        }
                        _ => return wrong("constants", rest),
                    }
                }
                Constant::Aggregate(self.ty(ty)?, variant.small()?, fields)
            }
            ("repeat_constant", [ty, count, of]) => {
                Constant::Repeat(self.ty(ty)?, count.small()?, Box::new(self.constant(of)?))
            }
            ("function_constant", [id, arguments]) => {
                Constant::Function(self.id(id)?, self.indices(arguments)?)
            }
            ("table_constant", [index]) => Constant::Table(index.small()?),
            ("static_constant", [id, offset]) => Constant::Static(self.id(id)?, offset.small()?),
            _ => return wrong("a constant", it),
        })
    }

    /// Adds a definition, whose constructor is the front end's `Definition`.
    pub fn define(&mut self, it: &Tree) -> Result<()> {
        match it.head()? {
            ("of_type", [id, of]) => {
                let (id, of) = (self.id(id)?, self.type_definition(of)?);
                self.program.types.entry(id).or_insert_with(|| Rc::new(of));
            }
            ("of_impl", [id, of]) => {
                let (id, of) = (self.id(id)?, self.impl_of(of)?);
                self.program.impls.entry(id).or_insert_with(|| Rc::new(of));
            }
            ("of_code", [id, of]) => {
                let (id, of) = (self.id(id)?, self.function(of)?);
                self.program.functions.entry(id).or_insert_with(|| Rc::new(of));
            }
            ("of_static", [of]) => {
                let id = self.id(of.field("id")?)?;
                let it = Static {
                    terms: self.terms(of.field("terms")?)?,
                    ty: self.ty(of.field("type")?)?,
                    initial: self.constant(of.field("initial")?)?,
                    writable: of.field("writable")?.flag()?,
                };
                self.program.statics.entry(id).or_insert_with(|| Rc::new(it));
            }
            ("of_thread_local", [id, of]) => {
                let id = self.id(id)?;
                let it = ThreadLocal { terms: self.terms(of.field("terms")?)?, ty: self.ty(of.field("type")?)? };
                self.program.thread_locals.entry(id).or_insert_with(|| Rc::new(it));
            }
            _ => return wrong("a definition", it),
        }
        Ok(())
    }

    /// Adds the definitions of one of the front end's batches.
    pub fn batch(&mut self, it: &Tree) -> Result<()> {
        for skipped in it.field("skipped")?.items()? {
            if let Tree::Tuple(parts) = skipped
                && let [id, path, reason] = &parts[..]
            {
                let id = self.id(id)?;
                let path = path.bytes().unwrap_or_default();
                let mut reason = format!("{reason:?}");
                reason.truncate(reason.floor_char_boundary(300));
                self.program.paths.insert(id, path);
                self.program.skipped.insert(id, reason);
            }
        }
        for definition in it.field("definitions")?.items()? {
            self.define(definition)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_read_as_antt_prints_them() {
        let text = "record {failures = []; pieces = 1 ∷ 2 ∷ []; it = a.b.some {s = 3} (0, \"x\\\"y\")}";
        let tree = parse(text).unwrap();
        assert_eq!(tree.field("pieces").unwrap().items().unwrap().len(), 2);
        let (name, arguments) = tree.field("it").unwrap().head().unwrap();
        assert_eq!((name, arguments.len()), ("some", 1));
        let (_, word) = arguments[0].pair().unwrap();
        assert!(matches!(word, Tree::Text(it) if it == "x\"y"));
    }

    #[test]
    fn a_body_is_read_either_way() {
        let mut program = Program::default();
        let mut decoder = Decoder { program: &mut program };
        for text in ["seq unreachable (seq (exit 1) skip)", "unreachable ⨾ exit 1 ⨾ skip"] {
            let body = decoder.body(&parse(text).unwrap()).unwrap();
            assert!(matches!(body[..], [Statement::Unreachable, Statement::Exit(1)]));
        }
    }

    #[test]
    fn what_is_wrong_is_an_error() {
        for text in ["(", "a ∷ b", "[ 1 2 ]", "\"x", "1 )"] {
            assert!(parse(text).is_err(), "{text}");
        }
    }
}
