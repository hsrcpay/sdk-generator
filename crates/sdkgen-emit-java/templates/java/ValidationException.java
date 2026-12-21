{{ header }}

package {{ package }};

import java.util.List;

/** An argument breaks the API contract. Thrown before anything is sent. */
public final class ValidationException extends {{ prefix }}Exception {
    private static final long serialVersionUID = 1L;

    private final String label;
    private final transient List<String> issues;

    public ValidationException(String label, List<String> issues) {
        super("Invalid " + label + ": " + String.join("; ", issues));
        this.label = label;
        this.issues = List.copyOf(issues);
    }

    /** What was checked ({@code charges.create params}). */
    public String label() {
        return label;
    }

    /** Every problem found, one per entry. */
    public List<String> issues() {
        return issues;
    }
}
