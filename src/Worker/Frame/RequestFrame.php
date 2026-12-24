<?php

declare(strict_types=1);

namespace Ocean\Worker\Frame;

/**
 * A request as the runtime sent it (protocol version 2, ADR-0015): the
 * route it matched, with the route's parameters, and the HTTP request
 * itself. The method, target, headers and body are raw bytes: header
 * values need not be UTF-8, and the body may be binary.
 */
final readonly class RequestFrame
{
    /**
     * @param int                         $id      the runtime's request id; the response must carry it
     * @param int                         $route   the matched route's index in the artifact's table
     * @param list<int|string>            $params  the route's parameters in path order, typed as the route declares them
     * @param string                      $target  path and query, as received
     * @param list<array{string, string}> $headers name/value pairs in order, repeats kept
     */
    public function __construct(
        public int $id,
        public int $route,
        public array $params,
        public string $method,
        public string $target,
        public array $headers,
        public string $body,
    ) {}
}
