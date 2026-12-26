{{ header }}
//! Macros that keep the resource modules small and uniform.

/// A string enum of the API that keeps working when the API adds a value.
///
/// Generates the listed variants plus `Unknown(String)`, with `as_str`, `Display`, `From<&str>`, `From<String>`,
/// `Serialize` and `Deserialize`. An unknown value is kept as is, so it can be read, logged and sent back.
macro_rules! string_enum {
    (
        $(#[$meta:meta])*
        $vis:vis enum $name:ident {
            $( $(#[$variant_meta:meta])* $variant:ident = $value:literal ),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        $vis enum $name {
            $( $(#[$variant_meta])* $variant, )+
            /// A value this version of the SDK does not know yet.
            Unknown(String),
        }

        impl $name {
            /// The value as the API spells it.
            pub fn as_str(&self) -> &str {
                match self {
                    $( Self::$variant => $value, )+
                    Self::Unknown(value) => value,
                }
            }
        }

        impl ::std::fmt::Display for $name {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                match value {
                    $( $value => Self::$variant, )+
                    other => Self::Unknown(other.to_owned()),
                }
            }
        }

        impl From<String> for $name {
            fn from(value: String) -> Self {
                match value.as_str() {
                    $( $value => Self::$variant, )+
                    _ => Self::Unknown(value),
                }
            }
        }

        impl ::serde::Serialize for $name {
            fn serialize<S: ::serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(self.as_str())
            }
        }

        impl<'de> ::serde::Deserialize<'de> for $name {
            fn deserialize<D: ::serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                <String as ::serde::Deserialize>::deserialize(deserializer).map(Self::from)
            }
        }
    };
}
{% if has_patterns %}

/// Adds an issue when `$value` does not match `$regex`. The issue never holds the value: it can be a card number.
macro_rules! check_pattern {
    ($issues:expr, $path:expr, $value:expr, $regex:literal, $pattern:literal) => {
        static REGEX: ::std::sync::LazyLock<::regex_lite::Regex> =
            ::std::sync::LazyLock::new(|| ::regex_lite::Regex::new($regex).expect("checked by the generator"));
        if !REGEX.is_match($value) {
            $issues.push(format!("{} must match {}", $path, $pattern));
        }
    };
}
{% endif %}
