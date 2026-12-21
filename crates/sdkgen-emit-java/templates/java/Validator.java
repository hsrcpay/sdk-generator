{{ header }}

package {{ package }};

import com.fasterxml.jackson.databind.JsonNode;
import java.util.ArrayList;
import java.util.Iterator;
import java.util.List;
import java.util.Map;
import java.util.regex.Pattern;
import java.util.regex.PatternSyntaxException;

/**
 * Checks arguments against the API contract before anything is sent.
 *
 * <p>Types are JSON lists: {@code ["string"]}, {@code ["integer"]}, {@code ["number"]}, {@code ["boolean"]},
 * {@code ["any"]}, {@code ["literal", v]}, {@code ["array", T]}, {@code ["map", T]}, {@code ["model", name]},
 * {@code ["enum", [values]]}, {@code ["union", [T, ...]]}.
 */
final class Validator {
    private Validator() {
    }

    static void validate(String model, JsonNode value, String label) {
        List<String> issues = new ArrayList<>();
        model(model, value, "", issues);
        if (!issues.isEmpty()) {
            throw new ValidationException(label, issues);
        }
    }

    static void check(JsonNode spec, JsonNode value, String label) {
        List<String> issues = new ArrayList<>();
        type(spec, value, "", issues);
        if (!issues.isEmpty()) {
            throw new ValidationException(label, issues);
        }
    }

    private static String at(String path) {
        return path.isEmpty() ? "(root)" : path;
    }

    private static String join(String path, String key) {
        return path.isEmpty() ? key : path + "." + key;
    }

    private static void model(String name, JsonNode value, String path, List<String> issues) {
        JsonNode schema = Schemas.MODELS.get(name);
        if (schema == null) {
            return;
        }
        if (!value.isObject()) {
            issues.add(at(path) + ": expected an object");
            return;
        }
        JsonNode fields = schema.get("fields");
        for (Iterator<Map.Entry<String, JsonNode>> it = fields.fields(); it.hasNext();) {
            Map.Entry<String, JsonNode> entry = it.next();
            String key = entry.getKey();
            JsonNode field = entry.getValue();
            String here = join(path, key);
            if (!value.has(key)) {
                if (field.path("required").asBoolean(false)) {
                    issues.add(here + ": required");
                }
                continue;
            }
            JsonNode item = value.get(key);
            if (item.isNull()) {
                if (!field.path("nullable").asBoolean(false)) {
                    issues.add(here + ": must not be null");
                }
                continue;
            }
            type(field.get("type"), item, here, issues);
            constraints(field, item, here, issues);
        }
        if (!schema.path("open").asBoolean(false)) {
            for (Iterator<String> it = value.fieldNames(); it.hasNext();) {
                String key = it.next();
                if (!fields.has(key)) {
                    issues.add(join(path, key) + ": unknown field");
                }
            }
        }
    }

    private static void type(JsonNode spec, JsonNode value, String path, List<String> issues) {
        switch (spec.get(0).asText()) {
            case "string" -> {
                if (!value.isTextual()) {
                    issues.add(at(path) + ": expected a string");
                }
            }
            case "integer" -> {
                if (!value.isIntegralNumber()) {
                    issues.add(at(path) + ": expected an integer");
                }
            }
            case "number" -> {
                if (!value.isNumber()) {
                    issues.add(at(path) + ": expected a number");
                }
            }
            case "boolean" -> {
                if (!value.isBoolean()) {
                    issues.add(at(path) + ": expected a boolean");
                }
            }
            case "literal" -> {
                if (!value.equals(spec.get(1))) {
                    issues.add(at(path) + ": expected " + spec.get(1));
                }
            }
            case "enum" -> {
                boolean found = false;
                List<String> names = new ArrayList<>();
                for (JsonNode option : spec.get(1)) {
                    names.add(option.asText());
                    found |= option.equals(value);
                }
                if (!found) {
                    issues.add(at(path) + ": expected one of " + String.join(", ", names));
                }
            }
            case "array" -> {
                if (!value.isArray()) {
                    issues.add(at(path) + ": expected a list");
                    return;
                }
                for (int i = 0; i < value.size(); i++) {
                    type(spec.get(1), value.get(i), path + "[" + i + "]", issues);
                }
            }
            case "map" -> {
                if (!value.isObject()) {
                    issues.add(at(path) + ": expected an object");
                    return;
                }
                for (Iterator<Map.Entry<String, JsonNode>> it = value.fields(); it.hasNext();) {
                    Map.Entry<String, JsonNode> entry = it.next();
                    type(spec.get(1), entry.getValue(), join(path, entry.getKey()), issues);
                }
            }
            case "model" -> model(spec.get(1).asText(), value, path, issues);
            case "union" -> {
                for (JsonNode variant : spec.get(1)) {
                    List<String> attempt = new ArrayList<>();
                    type(variant, value, path, attempt);
                    if (attempt.isEmpty()) {
                        return;
                    }
                }
                issues.add(at(path) + ": matches none of the accepted shapes");
            }
            default -> {
                // "any"
            }
        }
    }

    private static void constraints(JsonNode field, JsonNode value, String path, List<String> issues) {
        if (value.isTextual()) {
            String text = value.asText();
            int length = text.codePointCount(0, text.length());
            if (field.has("min_length") && length < field.get("min_length").asLong()) {
                issues.add(path + ": must have at least " + field.get("min_length").asLong() + " characters");
            }
            if (field.has("max_length") && length > field.get("max_length").asLong()) {
                issues.add(path + ": must have at most " + field.get("max_length").asLong() + " characters");
            }
            if (field.has("pattern")) {
                String pattern = field.get("pattern").asText();
                try {
                    if (!Pattern.compile(pattern).matcher(text).find()) {
                        issues.add(path + ": must match " + pattern);
                    }
                } catch (PatternSyntaxException ignored) {
                    // A pattern Java cannot read is left to the API.
                }
            }
        } else if (value.isNumber()) {
            double number = value.asDouble();
            if (field.has("minimum")) {
                double low = field.get("minimum").asDouble();
                boolean exclusive = field.path("exclusive_minimum").asBoolean(false);
                if (number < low || (exclusive && number == low)) {
                    issues.add(path + ": must be " + (exclusive ? "greater than " : "at least ") + format(low));
                }
            }
            if (field.has("maximum") && number > field.get("maximum").asDouble()) {
                issues.add(path + ": must be at most " + format(field.get("maximum").asDouble()));
            }
        } else if (value.isArray()) {
            if (field.has("min_items") && value.size() < field.get("min_items").asLong()) {
                issues.add(path + ": must have at least " + field.get("min_items").asLong() + " items");
            }
            if (field.has("max_items") && value.size() > field.get("max_items").asLong()) {
                issues.add(path + ": must have at most " + field.get("max_items").asLong() + " items");
            }
        }
    }

    private static String format(double value) {
        return value == Math.rint(value) ? Long.toString((long) value) : Double.toString(value);
    }
}
