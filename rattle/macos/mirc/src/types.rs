// SPDX-License-Identifier: GPL-3.0-only

//! Types with their generic arguments filled in, and their layouts.
//!
//! These follow `logic/semantics/language/src/{Types,Layout}.antt` rule by rule, for the target
//! `x86_64`, whose sizes, alignments and byte order 64-bit Arm shares.

use crate::mir::*;
use std::collections::HashMap;
use std::rc::Rc;

/// An interned `Concrete`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct Con(pub u32);

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Concrete {
    Unit,
    Bool,
    RawPointer,
    NonNull,
    Int(IntTy),
    Float(u32),
    MaybeNan(u32),
    Array(Con, u64),
    Simd(Con, u64),
    MaybeUninit(Con),
    Instance(Id, Box<[Con]>),
    Const(u64),
    Witness(Id, Box<[Con]>),
}

pub const USIZE: IntTy = IntTy::unsigned(64);
pub const ISIZE: IntTy = IntTy::signed(64);

/// The numbers from `start` on. A whole word's niche has at most 2^64 of them.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Range {
    pub start: u128,
    pub size: u128,
}

impl Range {
    fn new(start: u128, size: u128) -> Range {
        Range { start, size }
    }

    fn end(self) -> u128 {
        self.start + self.size
    }

    fn contains(self, n: u128) -> bool {
        self.start <= n && n < self.end()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Niche {
    pub bytes: Range,
    pub numbers: Range,
}

#[derive(Clone, Debug)]
pub struct Layout {
    pub size: u64,
    pub align: u64,
    pub inhabited: bool,
    pub niche: Niche,
}

#[derive(Clone, Debug)]
pub struct Field {
    pub offset: u64,
    pub ty: Con,
}

/// Where the parts of an instance lie.
#[derive(Debug)]
pub struct Shape {
    pub variants: Vec<Vec<Field>>,
    pub tag: Range,
    pub tags: Vec<Option<u64>>,
    pub untagged: Option<u32>,
}

/// What has been found out about something whose rule looks at only so many levels.
#[derive(Clone)]
enum Known<T> {
    /// It needs this many.
    Found(T, u32),
    /// It has no value within this many.
    Fails(u32),
}

pub type Environment = Vec<Option<Con>>;

pub struct Types {
    pub program: Rc<Program>,
    numbers: HashMap<Concrete, Con>,
    concretes: Vec<Concrete>,
    /// How deeply each nests.
    depths: Vec<u32>,
    layouts: HashMap<Con, Known<Rc<Layout>>>,
    shapes: HashMap<Con, Option<Rc<Shape>>>,
    /// The terms of a witness's impl.
    entries: HashMap<(Con, Index), Known<Con>>,
}

const MAX_TYPE_SIZE: u128 = (1 << 63) - 1;

fn round_up(n: u128, align: u128) -> u128 {
    n.div_ceil(align) * align
}

fn int_align(size: u128) -> u128 {
    size.min(16)
}

/// 256^size.
fn count_of(size: u128) -> u128 {
    1 << (8 * size)
}

impl Types {
    pub fn new(program: Rc<Program>) -> Types {
        Types {
            program,
            numbers: HashMap::new(),
            concretes: Vec::new(),
            depths: Vec::new(),
            layouts: HashMap::new(),
            shapes: HashMap::new(),
            entries: HashMap::new(),
        }
    }

    pub fn intern(&mut self, it: Concrete) -> Con {
        if let Some(&number) = self.numbers.get(&it) {
            return number;
        }
        let number = Con(self.concretes.len() as u32);
        let below = match &it {
            Concrete::Array(of, _) | Concrete::Simd(of, _) | Concrete::MaybeUninit(of) => self.depth(*of),
            Concrete::Instance(_, arguments) | Concrete::Witness(_, arguments) => {
                arguments.iter().map(|it| self.depth(*it)).max().unwrap_or(0)
            }
            _ => 0,
        };
        self.depths.push(below + 1);
        self.concretes.push(it.clone());
        self.numbers.insert(it, number);
        number
    }

    pub fn get(&self, it: Con) -> &Concrete {
        &self.concretes[it.0 as usize]
    }

    pub fn depth(&self, it: Con) -> u32 {
        self.depths[it.0 as usize]
    }

    fn max_depth(&self) -> u32 {
        self.program.max_type_depth
    }

    // ---- Terms

    pub fn concrete_type(
        &mut self,
        ty: &Ty,
        lookup: &mut dyn FnMut(&mut Types, Index) -> Option<Con>,
    ) -> Option<Con> {
        let it = match ty {
            Ty::Unit => Concrete::Unit,
            Ty::Bool => Concrete::Bool,
            Ty::Usize => Concrete::Int(USIZE),
            Ty::Isize => Concrete::Int(ISIZE),
            Ty::RawPointer => Concrete::RawPointer,
            Ty::NonNull => Concrete::NonNull,
            Ty::Int(it) => Concrete::Int(*it),
            Ty::Float(bits) => Concrete::Float(*bits),
            Ty::MaybeNan(bits) => Concrete::MaybeNan(*bits),
            Ty::Array(element, count) => Concrete::Array(self.concrete_type(element, lookup)?, *count),
            Ty::Simd(lane, count) => Concrete::Simd(self.concrete_type(lane, lookup)?, *count),
            Ty::MaybeUninit(inner) => Concrete::MaybeUninit(self.concrete_type(inner, lookup)?),
            Ty::Named(id) => Concrete::Instance(*id, Box::new([])),
            Ty::Generic(index) => return lookup(self, *index),
        };
        Some(self.intern(it))
    }

    /// The type in an environment.
    pub fn type_in(&mut self, environment: &Environment, ty: &Ty) -> Option<Con> {
        self.concrete_type(ty, &mut |_, index| environment.get(index as usize).copied().flatten())
    }

    /// A term's value and how many levels of parts it needs, within `depth`.
    fn term(
        &mut self,
        term: &Term,
        depth: u32,
        lookup: &mut dyn FnMut(&mut Types, Index) -> Option<(Con, u32)>,
    ) -> Option<(Con, u32)> {
        let mut levels = 0;
        let mut find = |types: &mut Types, index: Index| {
            let (it, own) = lookup(types, index)?;
            levels = levels.max(own);
            Some(it)
        };
        let it = match term {
            Term::Type(ty) => {
                let it = self.concrete_type(ty, &mut find)?;
                return Some((it, levels));
            }
            Term::Named(id, arguments) => {
                let arguments = arguments.iter().map(|it| find(self, *it)).collect::<Option<_>>()?;
                Concrete::Instance(*id, arguments)
            }
            Term::Const(n) => Concrete::Const(u64::try_from(*n).ok()?),
            Term::Array(element, count) => {
                let element = find(self, *element)?;
                let count = find(self, *count)?;
                Concrete::Array(element, self.as_const(count)?)
            }
            Term::Simd(lane, count) => {
                let lane = find(self, *lane)?;
                let count = find(self, *count)?;
                Concrete::Simd(lane, self.as_const(count)?)
            }
            Term::Impl(id, arguments) => {
                let arguments = arguments.iter().map(|it| find(self, *it)).collect::<Option<_>>()?;
                Concrete::Witness(*id, arguments)
            }
            Term::Apply(witness, arguments) => {
                let more = arguments.iter().map(|it| find(self, *it)).collect::<Option<Vec<_>>>()?;
                let witness = find(self, *witness)?;
                let Concrete::Witness(id, own) = self.get(witness) else { return None };
                Concrete::Witness(*id, own.iter().copied().chain(more).collect())
            }
            Term::Part(witness, index) => {
                let witness = find(self, *witness)?;
                let (it, own) = self.part_within(witness, *index, depth)?;
                return Some((it, levels.max(own)));
            }
        };
        Some((self.intern(it), levels))
    }

    pub fn as_const(&self, it: Con) -> Option<u64> {
        if let Concrete::Const(n) = self.get(it) { Some(*n) } else { None }
    }

    pub fn witness(&self, it: Con) -> Option<(Id, Rc<Impl>, Box<[Con]>)> {
        let Concrete::Witness(id, arguments) = self.get(it) else { return None };
        Some((*id, self.program.impls.get(id)?.clone(), arguments.clone()))
    }

    fn part_within(&mut self, witness: Con, index: u32, depth: u32) -> Option<(Con, u32)> {
        let below = depth.checked_sub(1)?;
        let (_, it, _) = self.witness(witness)?;
        let (found, levels) = self.entry(witness, *it.parts.get(index as usize)?, below)?;
        Some((found, levels + 1))
    }

    /// An associated type of a witness, or a witness of a supertrait.
    pub fn part_of(&mut self, witness: Con, index: u32) -> Option<Con> {
        Some(self.part_within(witness, index, self.max_depth())?.0)
    }

    /// A parameter or a term of a witness's impl. A term with no value is harmless until it is used,
    /// so only those that this one needs are worked out.
    fn entry(&mut self, witness: Con, index: Index, depth: u32) -> Option<(Con, u32)> {
        match self.entries.get(&(witness, index)) {
            Some(Known::Found(it, levels)) if *levels <= depth => return Some((*it, *levels)),
            Some(Known::Found(..)) => return None,
            Some(Known::Fails(most)) if depth <= *most => return None,
            _ => {}
        }
        let (_, it, arguments) = self.witness(witness)?;
        if arguments.len() != it.generics.parameter_count as usize {
            return None;
        }
        if let Some(&argument) = arguments.get(index as usize) {
            return Some((argument, 0));
        }
        let term = it.generics.terms.get(index as usize - arguments.len())?;
        let found = self.term(term, depth, &mut |types, other| {
            if other < index { types.entry(witness, other, depth) } else { None }
        });
        let known = match found {
            Some((it, levels)) => Known::Found(it, levels),
            None => Known::Fails(depth),
        };
        self.entries.insert((witness, index), known);
        found
    }

    /// The values of an item's parameters and terms.
    pub fn instantiate(&mut self, generics: &Generics, arguments: &[Con]) -> Option<Environment> {
        if arguments.len() != generics.parameter_count as usize {
            return None;
        }
        let mut environment = arguments.iter().copied().map(Some).collect();
        self.add_terms(&generics.terms, &mut environment);
        Some(environment)
    }

    pub fn add_terms(&mut self, terms: &[Term], environment: &mut Environment) {
        for term in terms {
            let found = self.term(term, self.max_depth(), &mut |_, index| {
                Some((environment.get(index as usize).copied().flatten()?, 0))
            });
            environment.push(found.map(|it| it.0));
        }
    }

    /// The function that a witness has for a method, with its generic arguments.
    pub fn method_of(&mut self, witness: Con, index: u32, more: &[Con]) -> Option<(Id, Vec<Con>)> {
        let (_, it, _) = self.witness(witness)?;
        let (id, own) = it.methods.get(index as usize)?;
        let mut arguments = Vec::with_capacity(own.len() + more.len());
        for index in own {
            arguments.push(self.entry(witness, *index, self.max_depth())?.0);
        }
        arguments.extend_from_slice(more);
        Some((*id, arguments))
    }

    // ---- Layouts

    pub fn layout(&mut self, ty: Con) -> Option<Rc<Layout>> {
        Some(self.layout_within(ty, self.max_depth() + 1)?.0)
    }

    pub fn size(&mut self, ty: Con) -> Option<u64> {
        Some(self.layout(ty)?.size)
    }

    fn layout_within(&mut self, ty: Con, depth: u32) -> Option<(Rc<Layout>, u32)> {
        match self.layouts.get(&ty) {
            Some(Known::Found(it, levels)) if *levels <= depth => return Some((it.clone(), *levels)),
            Some(Known::Found(..)) => return None,
            Some(Known::Fails(most)) if depth <= *most => return None,
            _ => {}
        }
        let found = depth.checked_sub(1).and_then(|below| self.new_layout(ty, below));
        let known = match &found {
            Some((it, levels)) => Known::Found(it.clone(), *levels),
            None => Known::Fails(depth),
        };
        self.layouts.insert(ty, known);
        found
    }

    fn new_layout(&mut self, ty: Con, below: u32) -> Option<(Rc<Layout>, u32)> {
        let scalar = |size: u64, niche: Niche| {
            let align = int_align(size as u128).max(1) as u64;
            Some((Rc::new(Layout { size, align, inhabited: true, niche }), 1))
        };
        let first_byte = |start, size| Niche { bytes: Range::new(0, 1), numbers: Range::new(start, size) };
        match self.get(ty).clone() {
            Concrete::Unit => scalar(0, Niche::default()),
            Concrete::Bool => scalar(1, first_byte(2, 254)),
            Concrete::Int(it) => scalar(it.bits as u64 / 8, Niche::default()),
            Concrete::Float(bits) | Concrete::MaybeNan(bits) => scalar(bits as u64 / 8, Niche::default()),
            Concrete::RawPointer => scalar(8, Niche { bytes: Range::new(0, 8), numbers: Range::default() }),
            Concrete::NonNull => scalar(8, Niche { bytes: Range::new(0, 8), numbers: Range::new(0, 1) }),
            Concrete::Const(_) | Concrete::Witness(..) => None,
            Concrete::MaybeUninit(inner) => {
                let (it, levels) = self.layout_within(inner, below)?;
                let layout = Layout { size: it.size, align: it.align, inhabited: true, niche: Niche::default() };
                Some((Rc::new(layout), levels + 1))
            }
            Concrete::Array(element, count) => {
                let (it, levels) = self.layout_within(element, below)?;
                let size = small(it.size as u128 * count as u128)?;
                let layout = Layout {
                    size,
                    align: it.align,
                    inhabited: count == 0 || it.inhabited,
                    niche: if count == 0 { Niche::default() } else { it.niche },
                };
                Some((Rc::new(layout), levels + 1))
            }
            Concrete::Simd(lane, count) => {
                use Concrete::*;
                if !matches!(self.get(lane), Bool | RawPointer | NonNull | Int(_) | Float(_) | MaybeNan(_))
                    || !count.is_power_of_two()
                {
                    return None;
                }
                let (it, levels) = self.layout_within(lane, below)?;
                let size = small(it.size as u128 * count as u128)?;
                let layout = Layout { size, align: size, inhabited: true, niche: it.niche };
                Some((Rc::new(layout), levels + 1))
            }
            Concrete::Instance(id, arguments) => {
                let definition = self.program.types.get(&id)?.clone();
                let variants = self.variants_of(&definition, &arguments)?;
                let mut extents = Vec::new();
                let mut levels = 0;
                for variant in &variants {
                    let mut own = Vec::new();
                    for field in variant {
                        let (it, needed) = self.layout_within(*field, below)?;
                        levels = levels.max(needed);
                        own.push(it);
                    }
                    extents.push(own);
                }
                let it = arrange(&definition.repr, &extents)?;
                if !self.is_supported(&definition.repr, &variants, it.size) {
                    return None;
                }
                let mut layout = Layout {
                    size: small(it.size)?,
                    align: it.align as u64,
                    inhabited: it.inhabited,
                    niche: it.niche,
                };
                if let Some((first, last)) = definition.repr.valid {
                    let count = count_of(it.size);
                    let past = (last + 1).min(count);
                    layout.niche = Niche {
                        bytes: Range::new(0, it.size),
                        numbers: Range::new(past % count, count - (past - first)),
                    };
                }
                if definition.hides_niche {
                    layout.niche = Niche::default();
                }
                let fields = |(types, offsets): (&Vec<Con>, &Vec<u128>)| {
                    let field = |(ty, offset): (&Con, &u128)| Field { offset: *offset as u64, ty: *ty };
                    types.iter().zip(offsets).map(field).collect()
                };
                let shape = Shape {
                    variants: variants.iter().zip(&it.offsets).map(fields).collect(),
                    tag: it.tag,
                    tags: it.tags.iter().map(|tag| tag.map(|n| n as u64)).collect(),
                    untagged: it.untagged,
                };
                self.shapes.insert(ty, Some(Rc::new(shape)));
                Some((Rc::new(layout), levels + 1))
            }
        }
    }

    fn variants_of(&mut self, definition: &TypeDefinition, arguments: &[Con]) -> Option<Vec<Vec<Con>>> {
        let environment = self.instantiate(&definition.generics, arguments)?;
        let mut variants = Vec::with_capacity(definition.variants.len());
        for variant in &definition.variants {
            let types = variant.iter().map(|ty| self.type_in(&environment, ty));
            variants.push(types.collect::<Option<Vec<_>>>()?);
        }
        Some(variants)
    }

    /// The shape of an instance that has a layout. The parts of arrays and vectors follow a simpler rule.
    pub fn shape(&mut self, ty: Con) -> Option<Rc<Shape>> {
        self.layout(ty)?;
        self.shapes.get(&ty)?.clone()
    }

    fn is_supported(&self, repr: &Repr, variants: &[Vec<Con>], size: u128) -> bool {
        let is_order = |(fields, order): (&Vec<Con>, &Vec<u32>)| {
            order.is_empty()
                || order.len() == fields.len() && (0..fields.len() as u32).all(|number| order.contains(&number))
        };
        let tag_size = repr.tag.map_or(8, |ty| ty.bits as u128 / 8);
        let can_restrict = repr.valid.is_none_or(|(first, last)| {
            let [variant] = variants else { return false };
            let [field] = variant[..] else { return false };
            let Concrete::Int(ty) = self.get(field) else { return false };
            size == ty.bits as u128 / 8 && size <= 8 && first <= last && first < count_of(size)
        });
        variants.iter().zip(&repr.orders).all(is_order)
            && tag_size <= 8
            && fits_in(tag_size, &repr.discriminants)
            && repr.align > 0
            && (1u64 << 62).is_multiple_of(repr.align)
            && can_restrict
    }

    /// The offset and type of a part.
    pub fn field(&mut self, ty: Con, variant: u32, index: u32) -> Option<Field> {
        match *self.get(ty) {
            Concrete::Array(element, count) | Concrete::Simd(element, count) => {
                if variant != 0 || index as u64 >= count {
                    return None;
                }
                Some(Field { offset: self.size(element)? * index as u64, ty: element })
            }
            _ => self.shape(ty)?.variants.get(variant as usize)?.get(index as usize).cloned(),
        }
    }

    /// A name for messages, which ends early if it is long. Types share their parts, so one's whole name can
    /// be exponentially longer than what is stored of it.
    pub fn show(&self, ty: Con) -> String {
        let mut text = String::new();
        self.show_in(ty, &mut text);
        text
    }

    fn show_in(&self, ty: Con, text: &mut String) {
        const LONG: usize = 400;
        if text.len() > LONG {
            if !text.ends_with("..") {
                text.push_str("..");
            }
            return;
        }
        let mut list = |start: String, items: &[Con], end: String| {
            text.push_str(&start);
            for (index, it) in items.iter().enumerate() {
                if text.len() > LONG && text.ends_with("..") {
                    break;
                }
                if index > 0 {
                    text.push_str(", ");
                }
                self.show_in(*it, text);
            }
            text.push_str(&end);
        };
        match self.get(ty) {
            Concrete::Unit => text.push_str("()"),
            Concrete::Bool => text.push_str("bool"),
            Concrete::RawPointer => text.push_str("raw"),
            Concrete::NonNull => text.push_str("ref"),
            Concrete::Int(it) => text.push_str(&format!("{}{}", if it.signed { 'i' } else { 'u' }, it.bits)),
            Concrete::Float(bits) => text.push_str(&format!("f{bits}")),
            Concrete::MaybeNan(bits) => text.push_str(&format!("nan{bits}")),
            Concrete::Array(it, count) => list("[".into(), &[*it], format!("; {count}]")),
            Concrete::Simd(it, count) => list("simd[".into(), &[*it], format!("; {count}]")),
            Concrete::MaybeUninit(it) => list("uninit ".into(), &[*it], String::new()),
            Concrete::Instance(id, arguments) => {
                list(format!("{}<", self.program.name_of(*id)), arguments, ">".into())
            }
            Concrete::Const(n) => text.push_str(&n.to_string()),
            Concrete::Witness(id, arguments) => {
                list(format!("impl {}<", self.program.name_of(*id)), arguments, ">".into())
            }
        }
    }
}

impl Program {
    pub fn name_of(&self, id: Id) -> String {
        self.paths.get(&id).cloned().unwrap_or_else(|| format!("#{}", self.ids.name(id)))
    }
}

fn small(size: u128) -> Option<u64> {
    if size <= MAX_TYPE_SIZE { Some(size as u64) } else { None }
}

// ---- How variants are laid out

struct Case {
    index: u32,
    discriminant: i128,
    order: Vec<u32>,
    extents: Vec<Rc<Layout>>,
    size: u128,
    align: u128,
    niche: Niche,
}

struct Arrangement {
    size: u128,
    align: u128,
    inhabited: bool,
    niche: Niche,
    offsets: Vec<Vec<u128>>,
    tag: Range,
    tags: Vec<Option<u128>>,
    untagged: Option<u32>,
}

struct Plan {
    size: u128,
    align: u128,
    starts: Vec<u128>,
    tag: Range,
    tags: Vec<Option<u128>>,
    untagged: Option<u32>,
    niche: Niche,
}

/// The last item with the highest score.
fn last_best<'a, A, S: PartialOrd>(items: &'a [A], score: impl Fn(&A) -> S) -> Option<&'a A> {
    let mut best: Option<&A> = None;
    for item in items {
        if best.is_none_or(|it| score(item) >= score(it)) {
            best = Some(item);
        }
    }
    best
}

fn place_in_order(order: &[u32], start: u128, extents: &[Rc<Layout>]) -> Vec<u128> {
    let mut offsets = vec![0; extents.len()];
    let mut at = start;
    let mut place = |number: usize| {
        let Some(it) = extents.get(number) else { return };
        at = round_up(at, it.align as u128);
        offsets[number] = at;
        at += it.size as u128;
    };
    if order.is_empty() {
        (0..extents.len()).for_each(&mut place);
    } else {
        order.iter().for_each(|number| place(*number as usize));
    }
    offsets
}

fn fields_end(offsets: &[u128], extents: &[Rc<Layout>]) -> u128 {
    offsets.iter().zip(extents).map(|(offset, it)| offset + it.size as u128).max().unwrap_or(0)
}

fn best_niche(size: u128, niches: &[Niche]) -> Niche {
    let most = niches.iter().map(|gap| gap.numbers.size).max().unwrap_or(0);
    let equals: Vec<Niche> =
        niches.iter().filter(|gap| gap.numbers.size >= most.max(1)).copied().collect();
    let first = last_best(&equals, |gap| size.saturating_sub(gap.bytes.start));
    let last = last_best(&equals, |gap| gap.bytes.start);
    let (Some(first), Some(last)) = (first, last) else { return Niche::default() };
    if first.bytes.start > 0 && size.saturating_sub(first.bytes.end()) < last.bytes.start { *last } else { *first }
}

fn takes_no_room(it: &Layout) -> bool {
    it.size == 0 && it.align == 1
}

impl Case {
    fn new(repr: &Repr, index: usize, extents: &[Rc<Layout>]) -> Case {
        let order = repr.orders.get(index).cloned().unwrap_or_default();
        let offsets = place_in_order(&order, 0, extents);
        let widest = extents.iter().map(|it| it.align as u128).max().unwrap_or(0);
        let align = widest.max(repr.align as u128).max(1);
        let size = round_up(fields_end(&offsets, extents), align);
        let moved = |(offset, it): (&u128, &Rc<Layout>)| Niche {
            bytes: Range::new(offset + it.niche.bytes.start, it.niche.bytes.size),
            numbers: it.niche.numbers,
        };
        let niches: Vec<Niche> = offsets.iter().zip(extents).map(moved).collect();
        Case {
            index: index as u32,
            discriminant: repr.discriminants.get(index).copied().unwrap_or(index as i128),
            order,
            extents: extents.to_vec(),
            size,
            align,
            niche: best_niche(size, &niches),
        }
    }

    /// The fields in their order in memory.
    fn in_memory(&self) -> Vec<&Rc<Layout>> {
        let ordered: Option<Vec<_>> = self.order.iter().map(|it| self.extents.get(*it as usize)).collect();
        match ordered {
            Some(it) if !it.is_empty() => it,
            _ => self.extents.iter().collect(),
        }
    }

    fn has_no_values(&self) -> bool {
        self.extents.iter().any(|it| !it.inhabited)
    }

    fn is_present(&self) -> bool {
        !(self.has_no_values() && self.extents.iter().all(|it| takes_no_room(it)))
    }
}

fn fits_in(size: u128, numbers: &[i128]) -> bool {
    let below_zero = numbers.iter().map(|n| n.min(&0).unsigned_abs()).max().unwrap_or(0);
    let above = numbers.iter().map(|n| *n.max(&0) as u128).max().unwrap_or(0);
    let limit = if below_zero == 0 { count_of(size) } else { count_of(size) / 2 };
    below_zero <= limit && above < limit
}

fn longest_gap(count: u128, used: &[u128]) -> Range {
    let steps = |from: u128, to: u128| (to + count - from - 1) % count;
    let greatest = used.iter().copied().max().unwrap_or(0);
    let gaps: Vec<(u128, u128)> = used
        .iter()
        .map(|n| (*n, used.iter().map(|to| steps(*n, *to)).min().unwrap_or(count).min(count)))
        .collect();
    match last_best(&gaps, |(n, free)| (*free, steps(*n, greatest))) {
        Some((n, free)) => Range::new((n + 1) % count, *free),
        None => Range::new(1, count - 1),
    }
}

fn takes_the_end(gap: Niche, wanted: u128) -> bool {
    let count = count_of(gap.bytes.size);
    let first_valid = gap.numbers.end() % count;
    let last_valid = (gap.numbers.start + count - 1) % count;
    let from_zero = |n: u128| (n % count).min(count - n % count);
    let is_like_bool = first_valid == 0 && last_valid == 1;
    if wanted == 1 && !is_like_bool {
        from_zero((gap.numbers.end()).saturating_sub(1)) <= from_zero(gap.numbers.start)
    } else {
        first_valid <= last_valid
            && if first_valid + last_valid < count { wanted <= first_valid } else { count < last_valid + wanted }
    }
}

struct Cases(Vec<Case>);

impl Cases {
    fn align(&self) -> u128 {
        self.0.iter().map(|case| case.align).max().unwrap_or(0).max(1)
    }

    fn with_no_tag(&self) -> Plan {
        let only = self.0.iter().find(|case| case.is_present());
        Plan {
            size: round_up(self.0.iter().map(|case| case.size).max().unwrap_or(0), self.align()),
            align: self.align(),
            starts: vec![0; self.0.len()],
            tag: Range::default(),
            tags: vec![None; self.0.len()],
            untagged: only.map(|case| case.index),
            niche: only.map_or(Niche::default(), |case| case.niche),
        }
    }

    fn discriminants(&self) -> Vec<i128> {
        self.0.iter().filter(|case| !case.has_no_values()).map(|case| case.discriminant).collect()
    }

    fn tag_size(&self) -> u128 {
        let first_field = |case: &Case| {
            case.in_memory().iter().find(|it| !takes_no_room(it)).map_or(32, |it| it.align as u128)
        };
        let room = self.0.iter().map(first_field).min().unwrap_or(32).min(32);
        let discriminants = self.discriminants();
        let narrowest = [1, 2, 4].into_iter().find(|size| fits_in(*size, &discriminants)).unwrap_or(8);
        if room <= 16 && int_align(room) == room { narrowest.max(room.min(8)) } else { narrowest }
    }

    fn with_tag_in_front(&self, size: u128) -> Plan {
        let align = int_align(size).max(self.align());
        let count = count_of(size);
        let number = |discriminant: i128| discriminant.rem_euclid(count as i128) as u128;
        let end = |case: &Case| fields_end(&place_in_order(&case.order, size, &case.extents), &case.extents);
        let last_byte = self.0.iter().map(end).max().unwrap_or(0);
        let numbers: Vec<u128> = self.discriminants().into_iter().map(number).collect();
        Plan {
            size: round_up(size.max(last_byte), align),
            align,
            starts: vec![size; self.0.len()],
            tag: Range::new(0, size),
            tags: self.0.iter().map(|case| (!case.has_no_values()).then(|| number(case.discriminant))).collect(),
            untagged: None,
            niche: Niche { bytes: Range::new(0, size), numbers: longest_gap(count, &numbers) },
        }
    }

    fn with_tag_in_niche(&self) -> Option<Plan> {
        let host = last_best(&self.0, |case| case.size)?;
        let gap = host.niche;
        let is_host = |case: &Case| case.index == host.index;
        let guests: Vec<u128> = self
            .0
            .iter()
            .filter(|case| case.is_present() && !is_host(case))
            .map(|case| case.index as u128)
            .collect();
        let lowest = guests.iter().copied().min().unwrap_or(u128::MAX).min(self.0.len() as u128);
        let greatest = guests.iter().copied().max().unwrap_or(0);
        let indices = Range::new(lowest, (greatest + 1).saturating_sub(lowest));
        if indices.size > gap.numbers.size {
            return None;
        }
        let left = gap.numbers.size - indices.size;
        let at_end = takes_the_end(gap, indices.size);
        let first_tag = gap.numbers.start + if at_end { left } else { 0 };
        let size = round_up(host.size, self.align());
        let start = |case: &Case| {
            if is_host(case) || case.size <= gap.bytes.start { 0 } else { round_up(gap.bytes.end(), case.align) }
        };
        if !self.0.iter().all(|case| start(case) + case.size <= size) {
            return None;
        }
        let tag_of = |case: &Case| {
            let index = case.index as u128;
            (indices.contains(index) && !is_host(case))
                .then(|| (first_tag + index - lowest) % count_of(gap.bytes.size))
        };
        Some(Plan {
            size,
            align: self.align(),
            starts: self.0.iter().map(start).collect(),
            tag: gap.bytes,
            tags: self.0.iter().map(tag_of).collect(),
            untagged: Some(host.index),
            niche: Niche {
                bytes: gap.bytes,
                numbers: Range::new(gap.numbers.start + if at_end { 0 } else { indices.size }, left),
            },
        })
    }

    fn best_plan(&self) -> Plan {
        if self.0.iter().filter(|case| case.is_present()).count() <= 1 {
            return self.with_no_tag();
        }
        let plain = self.with_tag_in_front(self.tag_size());
        match self.with_tag_in_niche() {
            Some(other)
                if other.size < plain.size
                    || other.size == plain.size && plain.niche.numbers.size < other.niche.numbers.size =>
            {
                other
            }
            _ => plain,
        }
    }
}

fn arrange(repr: &Repr, variants: &[Vec<Rc<Layout>>]) -> Option<Arrangement> {
    let cases = Cases(variants.iter().enumerate().map(|(index, it)| Case::new(repr, index, it)).collect());
    let plan = match repr.tag {
        Some(ty) => cases.with_tag_in_front(ty.bits as u128 / 8),
        None => cases.best_plan(),
    };
    let mut tags: Vec<u128> = plan.tags.iter().copied().flatten().collect();
    tags.sort_unstable();
    if tags.windows(2).any(|pair| pair[0] == pair[1]) {
        return None;
    }
    let offsets = |(case, start): (&Case, &u128)| place_in_order(&case.order, *start, &case.extents);
    Some(Arrangement {
        size: plan.size,
        align: plan.align,
        inhabited: !cases.0.iter().all(Case::has_no_values),
        niche: plan.niche,
        offsets: cases.0.iter().zip(&plan.starts).map(offsets).collect(),
        tag: plan.tag,
        tags: plan.tags,
        untagged: plan.untagged,
    })
}
