<?php

declare(strict_types=1);

namespace Ocean\Http;

use Ocean\Worker\Frame\ResponseFrame;

/**
 * An HTTP response, as a Responder builds it: a status, headers in order
 * (repeats kept, as `set-cookie` needs) and a body of bytes.
 *
 *     Response::json(['id' => 42])
 *     Response::text('order 7 was cancelled', 410)
 *     Response::empty()->withHeader('location', '/orders/42')
 *
 * The status must be 100 to 599 (RFC 9110); the worker answers 500 for
 * any other when it sends the response. The runtime sets `content-length`
 * and the connection headers itself and drops any the response sets.
 */
final readonly class Response
{
    /**
     * @param list<array{string, string}> $headers
     */
    private function __construct(
        public int $status,
        public array $headers,
        public string $body,
    ) {}

    /** A plain text body, UTF-8. */
    public static function text(string $body, int $status = 200): self
    {
        return new self($status, [['content-type', 'text/plain; charset=utf-8']], $body);
    }

    /** An HTML body, UTF-8, sent as it is: escaping is the caller's. */
    public static function html(string $body, int $status = 200): self
    {
        return new self($status, [['content-type', 'text/html; charset=utf-8']], $body);
    }

    /**
     * $data encoded as JSON, with slashes and Unicode left as they are.
     *
     * @throws \JsonException for a value JSON cannot hold, such as invalid
     *                        UTF-8 or a resource; the worker loop answers 500
     */
    public static function json(mixed $data, int $status = 200): self
    {
        return new self(
            $status,
            [['content-type', 'application/json']],
            json_encode($data, \JSON_THROW_ON_ERROR | \JSON_UNESCAPED_SLASHES | \JSON_UNESCAPED_UNICODE),
        );
    }

    /** No body. */
    public static function empty(int $status = 204): self
    {
        return new self($status, [], '');
    }

    /**
     * This response with header $name set to $value: any header of that
     * name, compared without case, is replaced, as in PSR-7.
     */
    public function withHeader(string $name, string $value): self
    {
        $others = array_values(array_filter(
            $this->headers,
            static fn (array $header): bool => strcasecmp($header[0], $name) !== 0,
        ));

        return new self($this->status, [...$others, [$name, $value]], $this->body);
    }

    /**
     * This response with one more header after the ones it has, for the
     * headers that repeat, such as `set-cookie`.
     */
    public function withAddedHeader(string $name, string $value): self
    {
        return new self($this->status, [...$this->headers, [$name, $value]], $this->body);
    }

    /** The frame the worker sends to the runtime for this response. */
    public function toFrame(): ResponseFrame
    {
        return new ResponseFrame($this->status, $this->headers, $this->body);
    }
}
