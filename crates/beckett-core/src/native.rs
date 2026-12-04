//! Native-class knowledge: the engine's public API surface, used as
//! *data* only (SPEC §1). The table is generated from
//! `godot --dump-extension-api` (Godot 4.7.2) by a mechanical extractor
//! and embedded as JSON; no implementation source of any GDScript
//! analyzer was involved at any point.
//!
//! Since the ClassDB cure (v2 data, BUILD-LOG cure section), the
//! table also carries argument default values (from the dump's own
//! `default_value` fields), true return types for utility functions
//! and builtin methods (the dump's flat `return_type` shape), and
//! doc prose merged from the engine's published class-reference
//! data for 4.7.2 — the extension dump itself carries no prose.
//!
//! On top of the dump, a small hand-seeded table binds enum types to
//! the few properties whose dump type is plain `int` but whose
//! documented type (official class reference) is an enum — the
//! INT_AS_ENUM_WITHOUT_CAST rule needs the binding.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use serde::Deserialize;

use crate::types::Type;

/// One callable signature from the API dump. `doc` and the argument
/// `default`s ride along since the ClassDB cure (v2 data): the dump
/// itself carries the defaults, and the prose comes from the
/// engine's class-reference data for 4.7.2 (see BUILD-LOG).
#[derive(Debug, Clone, Deserialize)]
pub struct Sig {
    pub args: Vec<SigArg>,
    #[serde(rename = "return")]
    pub return_type: String,
    #[serde(default)]
    pub r#static: bool,
    #[serde(default)]
    pub vararg: bool,
    #[serde(default)]
    pub doc: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SigArg {
    pub name: String,
    #[serde(rename = "type")]
    pub type_name: String,
    #[serde(default, rename = "default")]
    pub default_value: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct NativeClass {
    pub inherits: Option<String>,
    #[serde(default)]
    pub properties: HashMap<String, String>,
    #[serde(default)]
    pub methods: HashMap<String, Sig>,
    #[serde(default)]
    pub enums: HashMap<String, Vec<String>>,
    #[serde(default)]
    pub constants: HashMap<String, serde_json::Value>,
    #[serde(default)]
    pub signals: Vec<String>,
    /// Class-reference prose (v2 data): brief + full description,
    /// raw BBCode as the class reference carries it.
    #[serde(default)]
    pub brief: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub property_docs: HashMap<String, String>,
    #[serde(default)]
    pub constant_docs: HashMap<String, String>,
    #[serde(default)]
    pub signal_docs: HashMap<String, String>,
    /// Signal argument lists from the dump's signal entries (v2
    /// data); signals without arguments have no entry here.
    #[serde(default)]
    pub signal_args: HashMap<String, Vec<SigArg>>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct NativeBuiltin {
    #[serde(default)]
    pub methods: HashMap<String, Sig>,
    #[serde(default)]
    pub members: HashMap<String, String>,
    #[serde(default)]
    pub enums: HashMap<String, Vec<String>>,
    #[serde(default)]
    pub constants: HashMap<String, serde_json::Value>,
    #[serde(default)]
    pub brief: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub property_docs: HashMap<String, String>,
    #[serde(default)]
    pub constant_docs: HashMap<String, String>,
}

#[derive(Debug, Deserialize)]
struct NativeDump {
    classes: HashMap<String, NativeClass>,
    builtins: HashMap<String, NativeBuiltin>,
    global_enums: HashMap<String, Vec<String>>,
    utility: HashMap<String, Sig>,
    singletons: Vec<String>,
    global_constants: Vec<String>,
    #[serde(default)]
    global_constant_docs: HashMap<String, String>,
}

/// The native database: classes, builtins, global enums, utility
/// functions, singletons — everything the analyzer resolves against.
#[derive(Clone)]
pub struct NativeDb {
    classes: HashMap<String, NativeClass>,
    builtins: HashMap<String, NativeBuiltin>,
    global_enums: HashMap<String, Vec<String>>,
    utility: HashMap<String, Sig>,
    singletons: HashSet<String>,
    global_constants: HashSet<String>,
    /// Prose for @GlobalScope / @GDScript constants (v2 data).
    global_constant_docs: HashMap<String, String>,
    /// (class, property) -> enum type name; seeded from the official
    /// class reference (see module docs).
    enum_properties: HashMap<(String, String), String>,
}

const NATIVE_JSON: &str = include_str!("../assets/native_api.json");

/// @GlobalScope constants the API dump does not list (official class
/// reference): all floats.
const SEEDED_GLOBAL_CONSTANTS: &[(&str, Type)] = &[
    ("PI", Type::Float),
    ("TAU", Type::Float),
    ("INF", Type::Float),
    ("NAN", Type::Float),
];

static BUNDLED: OnceLock<NativeDb> = OnceLock::new();

impl NativeDb {
    /// The bundled database (engine 4.7.2 dump), parsed once.
    pub fn bundled() -> &'static NativeDb {
        BUNDLED.get_or_init(|| {
            NativeDb::from_json(NATIVE_JSON).expect("bundled native_api.json is valid")
        })
    }

    pub fn from_json(json: &str) -> Result<NativeDb, serde_json::Error> {
        let dump: NativeDump = serde_json::from_str(json)?;
        let mut enum_properties = HashMap::new();
        // Official class reference: these InputEventKey properties are
        // typed as the `Key` enum (the API dump flattens them to int).
        for prop in ["physical_keycode", "keycode", "key_label"] {
            enum_properties.insert(
                ("InputEventKey".to_string(), prop.to_string()),
                "Key".to_string(),
            );
        }
        Ok(NativeDb {
            classes: dump.classes,
            builtins: dump.builtins,
            global_enums: dump.global_enums,
            utility: dump.utility,
            singletons: dump.singletons.into_iter().collect(),
            global_constants: dump.global_constants.into_iter().collect(),
            global_constant_docs: dump.global_constant_docs,
            enum_properties,
        })
    }

    pub fn is_class(&self, name: &str) -> bool {
        self.classes.contains_key(name)
    }

    pub fn is_builtin(&self, name: &str) -> bool {
        self.builtins.contains_key(name)
    }

    pub fn class(&self, name: &str) -> Option<&NativeClass> {
        self.classes.get(name)
    }

    pub fn builtin(&self, name: &str) -> Option<&NativeBuiltin> {
        self.builtins.get(name)
    }

    /// The native inheritance chain for `name`, nearest first, including
    /// `name` itself. Empty if `name` is not a native class.
    pub fn class_chain(&self, name: &str) -> Vec<String> {
        let mut chain = Vec::new();
        let mut cur = Some(name.to_string());
        let mut guard = 0usize;
        while let Some(c) = cur {
            if guard > 64 {
                break;
            }
            guard += 1;
            match self.classes.get(&c) {
                Some(nc) => {
                    chain.push(c);
                    cur = nc.inherits.clone();
                }
                None => break,
            }
        }
        chain
    }

    /// Find a property on a native class or its ancestors.
    /// Returns (declared type name, declaring class).
    pub fn find_property(&self, class: &str, prop: &str) -> Option<(String, String)> {
        for ancestor in self.class_chain(class) {
            if let Some(nc) = self.classes.get(&ancestor)
                && let Some(t) = nc.properties.get(prop)
            {
                return Some((t.clone(), ancestor));
            }
        }
        None
    }

    /// The class-reference prose for a property, walking the
    /// inheritance chain like `find_property` does.
    pub fn find_property_doc(&self, class: &str, prop: &str) -> Option<&str> {
        for ancestor in self.class_chain(class) {
            if let Some(doc) = self
                .classes
                .get(&ancestor)
                .and_then(|nc| nc.property_docs.get(prop))
            {
                return Some(doc);
            }
        }
        None
    }

    /// The class-reference prose for a constant on a native class or
    /// its ancestors.
    pub fn find_constant_doc(&self, class: &str, name: &str) -> Option<&str> {
        for ancestor in self.class_chain(class) {
            if let Some(doc) = self
                .classes
                .get(&ancestor)
                .and_then(|nc| nc.constant_docs.get(name))
            {
                return Some(doc);
            }
        }
        None
    }

    /// The class-reference prose for a signal on a native class or
    /// its ancestors.
    pub fn find_signal_doc(&self, class: &str, name: &str) -> Option<&str> {
        for ancestor in self.class_chain(class) {
            if let Some(doc) = self
                .classes
                .get(&ancestor)
                .and_then(|nc| nc.signal_docs.get(name))
            {
                return Some(doc);
            }
        }
        None
    }

    /// The argument list of a signal on a native class or its
    /// ancestors, from the dump's signal entries.
    pub fn find_signal_args(&self, class: &str, name: &str) -> Option<&Vec<SigArg>> {
        for ancestor in self.class_chain(class) {
            if let Some(args) = self
                .classes
                .get(&ancestor)
                .and_then(|nc| nc.signal_args.get(name))
            {
                return Some(args);
            }
        }
        None
    }

    /// The class-reference prose for a global (@GlobalScope /
    /// @GDScript) constant.
    pub fn global_constant_doc(&self, name: &str) -> Option<&str> {
        self.global_constant_docs.get(name).map(String::as_str)
    }

    /// Find a method on a native class or its ancestors.
    pub fn find_method(&self, class: &str, method: &str) -> Option<&Sig> {
        for ancestor in self.class_chain(class) {
            if let Some(nc) = self.classes.get(&ancestor)
                && let Some(sig) = nc.methods.get(method)
            {
                return Some(sig);
            }
        }
        None
    }

    /// Find a method on a native class or its ancestors, together
    /// with the declaring class (hover names the declarer).
    pub fn find_method_decl(&self, class: &str, method: &str) -> Option<(&Sig, String)> {
        for ancestor in self.class_chain(class) {
            if let Some(nc) = self.classes.get(&ancestor)
                && let Some(sig) = nc.methods.get(method)
            {
                return Some((sig, ancestor));
            }
        }
        None
    }

    /// The variant names of a global enum (`Key`, `Error`, ...).
    pub fn global_enum_values(&self, name: &str) -> Option<&Vec<String>> {
        self.global_enums.get(name)
    }

    /// Is `sub` a subclass of (or equal to) `sup` in the native chain?
    pub fn is_subclass(&self, sub: &str, sup: &str) -> bool {
        self.class_chain(sub).iter().any(|c| c == sup)
    }

    pub fn class_enum(&self, class: &str, enum_name: &str) -> bool {
        for ancestor in self.class_chain(class) {
            if let Some(nc) = self.classes.get(&ancestor)
                && nc.enums.contains_key(enum_name)
            {
                return true;
            }
        }
        false
    }

    pub fn global_enum(&self, name: &str) -> bool {
        self.global_enums.contains_key(name)
    }

    /// Iterate the global enums (name -> value names).
    pub fn global_enums_iter(&self) -> impl Iterator<Item = (&String, &Vec<String>)> {
        self.global_enums.iter()
    }

    pub fn utility(&self, name: &str) -> Option<&Sig> {
        self.utility.get(name)
    }

    pub fn is_singleton(&self, name: &str) -> bool {
        self.singletons.contains(name)
    }

    pub fn is_global_constant(&self, name: &str) -> bool {
        self.global_constants.contains(name)
            || SEEDED_GLOBAL_CONSTANTS.iter().any(|(n, _)| *n == name)
    }

    /// Type of a global-scope constant. The extension-API dump lists
    /// only the integer limit constants; the @GlobalScope float
    /// constants (PI, TAU, INF, NAN - official class reference) are
    /// seeded below.
    /// The raw JSON value of a global constant, when the dump
    /// carries one (hover renders evaluated values).
    pub fn global_constant_value(&self, name: &str) -> Option<&String> {
        self.global_constants.get(name)
    }

    pub fn global_constant_type(&self, name: &str) -> Option<Type> {
        for (n, t) in SEEDED_GLOBAL_CONSTANTS {
            if *n == name {
                return Some(t.clone());
            }
        }
        if self.global_constants.contains(name) {
            return Some(Type::Int);
        }
        None
    }

    /// The enum type bound to a property, if the seed table has one.
    pub fn enum_property_type(&self, class: &str, prop: &str) -> Option<Type> {
        // Walk the chain: the binding is recorded against the declaring
        // class, but callers usually hold a subclass instance.
        for ancestor in self.class_chain(class) {
            if let Some(enum_name) = self
                .enum_properties
                .get(&(ancestor.clone(), prop.to_string()))
            {
                return Some(Type::Enum {
                    owner: None,
                    name: enum_name.clone(),
                });
            }
        }
        None
    }

    /// Convert an API-dump type name into the analyzer's [`Type`].
    /// `enum::`-prefixed and dotted enum names become enum types;
    /// anything unrecognized becomes `Variant` (lenient).
    pub fn type_from_api(&self, name: &str) -> Type {
        match name {
            "void" => return Type::Void,
            "bool" => return Type::Bool,
            "int" => return Type::Int,
            "float" => return Type::Float,
            "String" => return Type::Str,
            "StringName" => return Type::StringName,
            "NodePath" => return Type::NodePath,
            "Variant" | "Nil" => return Type::Variant,
            "Array" => return Type::Builtin("Array".to_string()),
            "Dictionary" => return Type::Builtin("Dictionary".to_string()),
            "Callable" => return Type::Builtin("Callable".to_string()),
            "Signal" => return Type::Builtin("Signal".to_string()),
            _ => {}
        }
        if let Some(rest) = name.strip_prefix("enum::") {
            return self.enum_from_dotted(rest);
        }
        if let Some(rest) = name.strip_prefix("bitfield::") {
            let _ = rest;
            return Type::Int;
        }
        if name.contains('.') {
            return self.enum_from_dotted(name);
        }
        if name.starts_with("typedarray::") || name.starts_with("typedArray::") {
            return Type::Builtin("Array".to_string());
        }
        if self.is_builtin(name) {
            return Type::Builtin(name.to_string());
        }
        if self.is_class(name) {
            return Type::Object(name.to_string());
        }
        if self.global_enum(name) {
            return Type::Enum {
                owner: None,
                name: name.to_string(),
            };
        }
        Type::Variant
    }

    fn enum_from_dotted(&self, dotted: &str) -> Type {
        // Forms: "Class.Enum" or a bare global enum name.
        if let Some((owner, en)) = dotted.rsplit_once('.') {
            if self.class_enum(owner, en) || self.is_class(owner) {
                return Type::Enum {
                    owner: Some(owner.to_string()),
                    name: en.to_string(),
                };
            }
            return Type::Variant;
        }
        if self.global_enum(dotted) {
            return Type::Enum {
                owner: None,
                name: dotted.to_string(),
            };
        }
        Type::Variant
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_db_loads_and_resolves() {
        let db = NativeDb::bundled();
        assert!(db.is_class("Node2D"));
        let (ty, declarer) = db.find_property("Node2D", "scale").expect("scale exists");
        assert_eq!(declarer, "Node2D");
        assert_eq!(ty, "Vector2");
        let (_, declarer) = db
            .find_property("Node2D", "visible")
            .expect("visible exists");
        assert_eq!(declarer, "CanvasItem");
        assert!(matches!(
            db.enum_property_type("InputEventKey", "physical_keycode"),
            Some(Type::Enum { .. })
        ));
    }
}
