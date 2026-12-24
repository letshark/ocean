<?php

declare(strict_types=1);

namespace Ocean\Routing;

/**
 * Declares that an Action answers requests for $method on $path:
 *
 *     #[Route('GET', '/orders/{id}')]
 *     final readonly class ShowOrder
 *     {
 *         public function __invoke(int $id): ...
 *     }
 *
 * `sea build` reads these attributes from the source, never through
 * reflection at run time, and compiles them into the artifact:
 * - the manifest's route table, where a parameter takes its type from the
 *   `__invoke` argument of the same name (`{id}` with `int $id` becomes
 *   `{id:int}`);
 * - a RequestHandler that calls the Action of the route id it receives,
 *   with the route's parameters in path order (ADR-0015, version 2).
 *
 * The runtime matches each request in Rust, so an Action is only called for
 * a request its route names, with parameters of the declared types.
 * `tests/apps/hello` shows an application and its compiled artifact.
 */
#[\Attribute(\Attribute::TARGET_CLASS | \Attribute::IS_REPEATABLE)]
final readonly class Route
{
    /**
     * @param string $method GET, HEAD, POST, PUT, PATCH, DELETE or OPTIONS
     * @param string $path   `/`, or segments after `/`; a parameter is a whole
     *                       segment, `{name}`, named as the `__invoke` argument
     */
    public function __construct(
        public string $method,
        public string $path,
    ) {}
}
