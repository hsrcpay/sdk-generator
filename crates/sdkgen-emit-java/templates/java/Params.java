{{ header }}

package {{ package }};

import com.fasterxml.jackson.annotation.JsonValue;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.Map;

/**
 * Arguments of a call, built with the builder of a subclass. Only the fields you set are sent; a field set to
 * {@code null} is sent as an explicit JSON {@code null}.
 */
public abstract class Params {
    private final Map<String, Object> values;

    protected Params(Map<String, Object> values) {
        this.values = Collections.unmodifiableMap(new LinkedHashMap<>(values));
    }

    /** The fields that were set, by wire name. */
    @JsonValue
    public final Map<String, Object> toMap() {
        return values;
    }

    /** The names of the fields that were set, without their values: they can hold card numbers and secrets. */
    @Override
    public String toString() {
        return getClass().getSimpleName() + values.keySet();
    }
}
