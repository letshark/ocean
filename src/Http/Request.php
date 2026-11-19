<?php

declare(strict_types=1);

namespace Ocean\Http;

use Ocean\Worker\Frame\RequestFrame;

/**
 * An HTTP request as an Action receives it: the method, the path and query
 * as the client sent them, the headers and the body. The runtime has
 * matched the route already; the route's parameters reach the Action as
 * typed arguments of its `__invoke`, not through this object.
 *
 * Header values and the body are bytes: nothing here assumes UTF-8.
 */
final readonly class Request
{
    /**
     * @param list<array{string, string}> $headers name/value pairs in the order received, names in lower case
     */
    private function __construct(
        public string $method,
        public string $path,
        public string $query,
        private array $headers,
        public string $body,
    ) {}

    /** The request the runtime sent in $frame. */
    public static function fromFrame(RequestFrame $frame): self
    {
        $at = strpos($frame->target, '?');

        return new self(
            $frame->method,
            $at === false ? $frame->target : substr($frame->target, 0, $at),
            $at === false ? '' : substr($frame->target, $at + 1),
            array_map(static fn (array $header): array => [strtolower($header[0]), $header[1]], $frame->headers),
            $frame->body,
        );
    }

    /** The first value of header $name, compared without case; null when absent. */
    public function header(string $name): ?string
    {
        return $this->headerValues($name)[0] ?? null;
    }

    /**
     * Every value of header $name, in order, compared without case.
     *
     * @return list<string>
     */
    public function headerValues(string $name): array
    {
        $name = strtolower($name);
        $values = [];
        foreach ($this->headers as [$headerName, $value]) {
            if ($headerName === $name) {
                $values[] = $value;
            }
        }

        return $values;
    }

    /**
     * The value of query parameter $name, decoded; null when absent or when
     * it is not a single value (`a[]=1`, `a[b]=1`).
     */
    public function queryParam(string $name): ?string
    {
        parse_str($this->query, $params);
        $value = $params[$name] ?? null;

        return \is_string($value) ? $value : null;
    }
}
