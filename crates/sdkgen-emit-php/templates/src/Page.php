{{ header }}

namespace {{ namespace }};

use {{ namespace }}\Internal\HttpClient;
use {{ namespace }}\Internal\Request;

/**
 * One page of a list: the items in `data`{% for f in page_fields %}, `{{ f | camel }}`{% endfor %}.
 * Iterating a page walks every item of this page and the pages after it, fetching them as needed.
 *
 * @template T
 * @implements \IteratorAggregate<int, T>
 */
final class Page implements \IteratorAggregate
{
    /** @var list<T> */
    public readonly array $data;
{% for f in page_fields %}
    public readonly int ${{ f | camel }};
{% endfor %}

    /**
     * @param array<array-key, mixed> $body
     * @internal
     */
    public function __construct(
        array $body,
        private readonly HttpClient $http,
        private readonly Request $request,
        private readonly ?RequestOptions $options,
    ) {
        $items = $body[{{ page_items | php }}] ?? [];
        /** @var list<T> $data */
        $data = is_array($items) ? array_values($items) : [];
        $this->data = $data;
{% for f in page_fields %}
        $this->{{ f | camel }} = self::int($body[{{ f | php }}] ?? 0);
{% endfor %}
    }

    /** Whether a page follows this one. */
    public function hasNextPage(): bool
    {
        return $this->data !== [] && $this->page < $this->pages;
    }

    /**
     * The next page, or null on the last one.
     *
     * @return Page<T>|null
     */
    public function nextPage(): ?self
    {
        if (!$this->hasNextPage()) {
            return null;
        }
        $request = $this->request->withPage($this->page + 1);
        /** @var Page<T> $page */
        $page = new self($this->http->page($request, $this->options), $this->http, $request, $this->options);
        return $page;
    }

    /** @return \Generator<int, T> */
    public function getIterator(): \Generator
    {
        $page = $this;
        while ($page !== null) {
            foreach ($page->data as $item) {
                yield $item;
            }
            $page = $page->nextPage();
        }
    }

    private static function int(mixed $value): int
    {
        return is_int($value) ? $value : (is_numeric($value) ? (int) $value : 0);
    }
}
