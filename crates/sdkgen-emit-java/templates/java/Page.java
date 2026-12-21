{{ header }}

package {{ package }};

import com.fasterxml.jackson.databind.JavaType;
import com.fasterxml.jackson.databind.JsonNode;
import java.util.ArrayList;
import java.util.Iterator;
import java.util.List;
import java.util.NoSuchElementException;
import java.util.Optional;
import java.util.Spliterator;
import java.util.Spliterators;
import java.util.stream.Stream;
import java.util.stream.StreamSupport;

/**
 * One page of a list: the items in {@link #data()}{% for f in page_fields %}, {@code {{ f | camel }}}{% endfor %}.
 * Iterating a page walks every item of this page and the pages after it, fetching them as needed.
 *
 * @param <T> the item type
 */
public final class Page<T> implements Iterable<T> {
    private final List<T> data;
{% for f in page_fields %}
    private final long {{ f | camel }};
{% endfor %}
    private final HttpTransport http;
    private final Request request;
    private final RequestOptions options;
    private final JavaType itemType;

    Page(JsonNode body, HttpTransport http, Request request, RequestOptions options, JavaType itemType) {
        JsonNode items = body == null ? null : body.get({{ page_items | tojson }});
        List<T> data = new ArrayList<>();
        if (items != null && items.isArray()) {
            for (JsonNode item : items) {
                data.add(http.decode(item, itemType));
            }
        }
        this.data = List.copyOf(data);
{% for f in page_fields %}
        this.{{ f | camel }} = body == null ? 0 : body.path({{ f | tojson }}).asLong(0);
{% endfor %}
        this.http = http;
        this.request = request;
        this.options = options;
        this.itemType = itemType;
    }

    /** The items of this page. */
    public List<T> data() {
        return data;
    }
{% for f in page_fields %}

    public long {{ f | camel }}() {
        return {{ f | camel }};
    }
{% endfor %}

    /** Whether a page follows this one. */
    public boolean hasNextPage() {
        return !data.isEmpty() && page < pages;
    }

    /** The next page, or empty on the last one. */
    public Optional<Page<T>> nextPage() {
        if (!hasNextPage()) {
            return Optional.empty();
        }
        return Optional.of(http.page(request.withPage(page + 1), options, itemType));
    }

    /** Every item of this page and the pages after it. */
    @Override
    public Iterator<T> iterator() {
        return new Iterator<>() {
            private Page<T> current = Page.this;
            private int index;

            @Override
            public boolean hasNext() {
                while (index >= current.data.size()) {
                    Optional<Page<T>> next = current.nextPage();
                    if (next.isEmpty()) {
                        return false;
                    }
                    current = next.get();
                    index = 0;
                }
                return true;
            }

            @Override
            public T next() {
                if (!hasNext()) {
                    throw new NoSuchElementException();
                }
                return current.data.get(index++);
            }
        };
    }

    /** {@link #iterator()} as a stream. */
    public Stream<T> stream() {
        return StreamSupport.stream(Spliterators.spliteratorUnknownSize(iterator(), Spliterator.ORDERED), false);
    }
}
