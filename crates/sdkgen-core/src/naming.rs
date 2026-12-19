//! Identifier casing and English singular/plural rules.

use heck::{ToLowerCamelCase, ToShoutySnakeCase, ToSnakeCase, ToUpperCamelCase};
use indexmap::IndexMap;

/// `payment-links` → `PaymentLinks`.
pub fn pascal(text: &str) -> String {
    text.to_upper_camel_case()
}

/// `payment-links` → `paymentLinks`.
pub fn camel(text: &str) -> String {
    text.to_lower_camel_case()
}

/// `PaymentLinks` → `payment_links`.
pub fn snake(text: &str) -> String {
    text.to_snake_case()
}

/// `paymentLinks` → `PAYMENT_LINKS`.
pub fn shouty(text: &str) -> String {
    text.to_shouty_snake_case()
}

/// `PaymentLinks` → `payment-links`.
pub fn kebab(text: &str) -> String {
    snake(text).replace('_', "-")
}

/// Singular of the last word of `text`, keeping its casing style. `irregular` maps lowercase plurals to singulars.
pub fn singular(text: &str, irregular: &IndexMap<String, String>) -> String {
    map_last_word(text, |word| {
        let lower = word.to_ascii_lowercase();
        if let Some(found) = irregular.get(&lower) {
            return found.clone();
        }
        singular_word(&lower)
    })
}

/// Plural of the last word of `text`, keeping its casing style.
pub fn plural(text: &str) -> String {
    map_last_word(text, |word| plural_word(&word.to_ascii_lowercase()))
}

fn map_last_word(text: &str, f: impl Fn(&str) -> String) -> String {
    // Split on the last boundary: '-', '_', or a lowercase→uppercase change.
    let bytes = text.as_bytes();
    let mut start = 0;
    for i in 1..bytes.len() {
        let prev = bytes[i - 1];
        let cur = bytes[i];
        if prev == b'-' || prev == b'_' || (prev.is_ascii_lowercase() && cur.is_ascii_uppercase()) {
            start = i;
        }
    }
    let (head, word) = text.split_at(start);
    if word.is_empty() {
        return text.to_owned();
    }
    let replaced = f(word);
    let replaced = if word.chars().next().is_some_and(char::is_uppercase) {
        let mut chars = replaced.chars();
        chars.next().map(|c| c.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
    } else {
        replaced
    };
    format!("{head}{replaced}")
}

const UNCOUNTABLE: &[&str] =
    &["settings", "data", "metadata", "status", "news", "series", "species", "analytics", "info", "billing", "search"];

fn singular_word(word: &str) -> String {
    if UNCOUNTABLE.contains(&word) || word.len() < 3 {
        return word.to_owned();
    }
    if let Some(stem) = word.strip_suffix("ies") {
        return format!("{stem}y");
    }
    for suffix in ["sses", "shes", "ches", "xes", "zzes", "uses"] {
        if word.ends_with(suffix) {
            return word[..word.len() - 2].to_owned();
        }
    }
    if word.ends_with("ss") || word.ends_with("us") || word.ends_with("is") {
        return word.to_owned();
    }
    word.strip_suffix('s').map(str::to_owned).unwrap_or_else(|| word.to_owned())
}

fn plural_word(word: &str) -> String {
    if UNCOUNTABLE.contains(&word) {
        return word.to_owned();
    }
    if word.ends_with('y')
        && !word.ends_with("ay")
        && !word.ends_with("ey")
        && !word.ends_with("oy")
        && !word.ends_with("uy")
    {
        return format!("{}ies", &word[..word.len() - 1]);
    }
    if word.ends_with('s') || word.ends_with('x') || word.ends_with("ch") || word.ends_with("sh") || word.ends_with('z')
    {
        return format!("{word}es");
    }
    format!("{word}s")
}

/// Turns any text into a usable identifier stem: drops characters that are not alphanumeric.
pub fn sanitize(text: &str) -> String {
    let cleaned: String = text.chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.chars().next().is_some_and(|c| c.is_ascii_digit()) { format!("n {cleaned}") } else { cleaned }
}

/// An enum member name from its wire value: `requires_payment_method` → `REQUIRES_PAYMENT_METHOD`.
pub fn enum_member(value: &str) -> String {
    let stem = sanitize(value);
    if stem.is_empty() { "EMPTY".into() } else { shouty(&stem) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn singulars() {
        let none = IndexMap::new();
        assert_eq!(singular("customers", &none), "customer");
        assert_eq!(singular("payment-links", &none), "payment-link");
        assert_eq!(singular("PaymentLinks", &none), "PaymentLink");
        assert_eq!(singular("entitlement-grants", &none), "entitlement-grant");
        assert_eq!(singular("addresses", &none), "address");
        assert_eq!(singular("policies", &none), "policy");
        assert_eq!(singular("settings", &none), "settings");
        assert_eq!(singular("status", &none), "status");
        assert_eq!(singular("billing", &none), "billing");
        let mut irregular = IndexMap::new();
        irregular.insert("people".to_owned(), "person".to_owned());
        assert_eq!(singular("people", &irregular), "person");
    }

    #[test]
    fn plurals() {
        assert_eq!(plural("Customer"), "Customers");
        assert_eq!(plural("CustomerAddress"), "CustomerAddresses");
        assert_eq!(plural("RoutingPolicy"), "RoutingPolicies");
        assert_eq!(plural("PaymentLink"), "PaymentLinks");
    }

    #[test]
    fn cases() {
        assert_eq!(pascal("payment-links"), "PaymentLinks");
        assert_eq!(camel("payment-links"), "paymentLinks");
        assert_eq!(snake("markPrimary"), "mark_primary");
        assert_eq!(kebab("PaymentLinks"), "payment-links");
        assert_eq!(enum_member("requires_payment_method"), "REQUIRES_PAYMENT_METHOD");
        assert_eq!(enum_member("3ds"), "N_3DS");
    }
}
