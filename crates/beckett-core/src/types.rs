//! The analyzer's type lattice. Deliberately small: it models exactly
//! what the probed rules (SPEC §5.3) discriminate — numeric tower,
//! strings, builtins, object classes (native or script), and enums.
//! Everything unknown is `Variant`, which is *lenient everywhere*: a
//! Variant never produces a diagnostic. That asymmetry is the design's
//! false-positive defence.

/// A static type as the analyzer tracks it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Type {
    /// Function returns nothing.
    Void,
    /// Dynamic / unknown — the GDScript untyped value.
    Variant,
    Bool,
    Int,
    Float,
    Str,
    StringName,
    NodePath,
    /// A built-in value type by name: `Vector2`, `Color`, `Dictionary`,
    /// `Callable`, `Array` (untyped), `Signal`, `RID`, …
    Builtin(String),
    /// `Array[T]`.
    ArrayOf(Box<Type>),
    /// An object type: a native class or a `class_name` script class.
    Object(String),
    /// A named enum. `owner` is the declaring class for class enums,
    /// `None` for global enums (e.g. `Key`).
    Enum {
        owner: Option<String>,
        name: String,
    },
    /// The enum *type itself* used as a value (`Kind` in `Kind.ALPHA`).
    /// Member access on it yields the corresponding `Enum` type.
    EnumClass {
        owner: Option<String>,
        name: String,
    },
    /// The null literal's type.
    Null,
    /// Poison after an error; suppresses cascading diagnostics.
    Error,
}

impl Type {
    /// The engine's display name for this type, as used in diagnostic
    /// messages (`String`, `int`, class names verbatim).
    pub fn display(&self) -> String {
        match self {
            Type::Void => "void".to_string(),
            Type::Variant => "Variant".to_string(),
            Type::Bool => "bool".to_string(),
            Type::Int => "int".to_string(),
            Type::Float => "float".to_string(),
            Type::Str => "String".to_string(),
            Type::StringName => "StringName".to_string(),
            Type::NodePath => "NodePath".to_string(),
            Type::Builtin(name) => name.clone(),
            Type::ArrayOf(inner) => format!("Array[{}]", inner.display()),
            Type::Object(name) => name.clone(),
            Type::Enum { name, .. } => name.clone(),
            Type::EnumClass { name, .. } => name.clone(),
            Type::Null => "Null".to_string(),
            Type::Error => "<error>".to_string(),
        }
    }

    /// int-like for the INTEGER_DIVISION rule: plain ints and enums
    /// (enum values are ints at runtime; SPEC §5.3).
    pub fn is_int_like(&self) -> bool {
        matches!(self, Type::Int | Type::Enum { .. })
    }

    pub fn is_numeric(&self) -> bool {
        matches!(self, Type::Int | Type::Float | Type::Enum { .. })
    }
}

/// Outcome of checking `src` against a declared `dst` type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignCheck {
    /// Assignable, no diagnostic.
    Ok,
    /// float → int: NARROWING_CONVERSION warning.
    Narrowing,
    /// int → enum: INT_AS_ENUM_WITHOUT_CAST warning.
    IntAsEnum,
    /// Hard mismatch: the engine's error pair.
    Mismatch,
}

impl AssignCheck {
    /// Check assigning a value of type `src` into a slot of type
    /// `dst`, per the probed rules (SPEC §5.3). Object-to-object is
    /// lenient here (subclassing is the project's business); every
    /// other hard mismatch is reported.
    pub fn of(dst: &Type, src: &Type) -> AssignCheck {
        use Type::*;
        if matches!(dst, Variant | Error | EnumClass { .. })
            || matches!(src, Variant | Error | EnumClass { .. })
        {
            return AssignCheck::Ok;
        }
        if dst == src {
            return AssignCheck::Ok;
        }
        match (dst, src) {
            (_, Null) => match dst {
                Int | Float | Bool | Str | StringName | NodePath => AssignCheck::Mismatch,
                _ => AssignCheck::Ok,
            },
            (Float, Int) | (Float, Enum { .. }) => AssignCheck::Ok,
            (Int, Float) => AssignCheck::Narrowing,
            (Enum { .. }, Int) => AssignCheck::IntAsEnum,
            (Int, Enum { .. }) => AssignCheck::Ok,
            (Enum { name: a, .. }, Enum { name: b, .. }) => {
                if a == b {
                    AssignCheck::Ok
                } else {
                    AssignCheck::Mismatch
                }
            }
            (Str, StringName) | (StringName, Str) | (NodePath, Str) => AssignCheck::Ok,
            (Object(_), Object(_)) => AssignCheck::Ok,
            (Builtin(a), Builtin(b)) => {
                if a == b {
                    AssignCheck::Ok
                } else {
                    AssignCheck::Mismatch
                }
            }
            (Builtin(a), ArrayOf(_)) if a == "Array" => AssignCheck::Ok,
            (ArrayOf(_), Builtin(b)) if b == "Array" => AssignCheck::Ok,
            (ArrayOf(a), ArrayOf(b)) => {
                if a == b {
                    AssignCheck::Ok
                } else {
                    AssignCheck::Mismatch
                }
            }
            _ => AssignCheck::Mismatch,
        }
    }
}
