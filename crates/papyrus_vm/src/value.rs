//! Values of the virtual machine.

use std::{cell::RefCell, cmp::Ordering, fmt, rc::Rc};

use stdx::num::{f32_to_i32, i32_to_f32};

/// An object: an instance of a script, by index into [`crate::Vm`]'s objects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ObjId(pub usize);

/// What a type which is not an array is.
#[derive(Clone, Copy)]
pub(crate) enum BaseType {
    Int,
    Float,
    Bool,
    String,
    /// `var` and `None`: any value.
    Any,
    /// A script.
    Object,
}

impl BaseType {
    pub(crate) fn of(name: &str) -> BaseType {
        let is = |ty: &str| name.eq_ignore_ascii_case(ty);
        match () {
            () if is("int") => BaseType::Int,
            () if is("float") => BaseType::Float,
            () if is("bool") => BaseType::Bool,
            () if is("string") => BaseType::String,
            () if is("var") || is("none") => BaseType::Any,
            () => BaseType::Object,
        }
    }
}

/// A value.
#[derive(Clone, Debug, Default)]
pub enum Value {
    /// `None`, also the value of objects and arrays not set.
    #[default]
    None,
    /// `Int`
    Int(i32),
    /// `Float`
    Float(f32),
    /// `Bool`
    Bool(bool),
    /// `String`
    Str(Rc<str>),
    /// An object.
    Object(ObjId),
    /// An array, shared like in the game: arrays are references.
    Array(Rc<RefCell<Vec<Value>>>),
}

impl Value {
    /// The default value of a type, by name: `0` for `Int`, `None` for
    /// objects and arrays.
    pub fn default_of(ty: &str) -> Value {
        if ty.ends_with("[]") {
            return Value::None;
        }
        match BaseType::of(ty) {
            BaseType::Int => Value::Int(0),
            BaseType::Float => Value::Float(0.0),
            BaseType::Bool => Value::Bool(false),
            BaseType::String => Value::Str(Rc::from("")),
            BaseType::Any | BaseType::Object => Value::None,
        }
    }

    /// The value as an `Int`, like a cast.
    pub fn as_int(&self) -> i32 {
        match self {
            Value::Int(i) => *i,
            Value::Float(f) => f32_to_i32(*f),
            Value::Bool(b) => i32::from(*b),
            Value::Str(s) => f32_to_i32(parse_number(s)),
            _ => 0,
        }
    }

    /// The value as a `Float`, like a cast.
    pub fn as_float(&self) -> f32 {
        match self {
            Value::Int(i) => i32_to_f32(*i),
            Value::Float(f) => *f,
            Value::Bool(b) => {
                if *b {
                    1.0
                } else {
                    0.0
                }
            }
            Value::Str(s) => parse_number(s),
            _ => 0.0,
        }
    }

    /// The value as a `Bool`, like a cast or a condition.
    pub fn truthy(&self) -> bool {
        match self {
            Value::None => false,
            Value::Int(i) => *i != 0,
            Value::Float(f) => *f != 0.0,
            Value::Bool(b) => *b,
            Value::Str(s) => !s.is_empty(),
            Value::Object(_) => true,
            Value::Array(a) => !a.borrow().is_empty(),
        }
    }

    /// Whether the value is a number, for arithmetic and comparisons.
    fn is_float(&self) -> bool {
        matches!(self, Value::Float(_))
    }

    /// Equality like `==`: numbers by value, strings ignoring case.
    pub fn loose_eq(&self, other: &Value) -> bool {
        match (self, other) {
            (Value::None, Value::None) => true,
            (Value::Str(a), Value::Str(b)) => a.eq_ignore_ascii_case(b),
            (Value::Object(a), Value::Object(b)) => a == b,
            (Value::Array(a), Value::Array(b)) => Rc::ptr_eq(a, b),
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (a, b) if a.is_float() || b.is_float() => {
                a.as_float().partial_cmp(&b.as_float()) == Some(Ordering::Equal)
            }
            (Value::Int(_), _) | (_, Value::Int(_)) => self.as_int() == other.as_int(),
            _ => false,
        }
    }

    /// Ordering like `<`: numbers by value, strings ignoring case.
    pub fn compare(&self, other: &Value) -> Ordering {
        match (self, other) {
            (Value::Str(a), Value::Str(b)) => {
                let (a, b) = (a.bytes(), b.bytes());
                a.map(|b| b.to_ascii_lowercase()).cmp(b.map(|b| b.to_ascii_lowercase()))
            }
            (a, b) if a.is_float() || b.is_float() => {
                a.as_float().partial_cmp(&b.as_float()).unwrap_or(Ordering::Equal)
            }
            _ => self.as_int().cmp(&other.as_int()),
        }
    }
}

fn parse_number(s: &str) -> f32 {
    s.trim().parse().unwrap_or(0.0)
}

/// A value as `String` casts it: floats with 6 decimals like the game.
impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::None => f.write_str("None"),
            Value::Int(i) => write!(f, "{i}"),
            Value::Float(x) => write!(f, "{x:.6}"),
            Value::Bool(b) => f.write_str(if *b { "True" } else { "False" }),
            Value::Str(s) => f.write_str(s),
            Value::Object(id) => write!(f, "[object {}]", id.0),
            Value::Array(a) => write!(f, "[array of {}]", a.borrow().len()),
        }
    }
}
