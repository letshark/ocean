<?php

declare(strict_types=1);

namespace Ocean\TestApps\Hello;

use Ocean\Http\Response;
use Ocean\Routing\Route;

/**
 * An Action without route parameters. It depends on a request-scoped
 * service, so it is built per request too.
 */
#[Route('GET', '/hello')]
final readonly class Hello
{
    public function __construct(
        private Greeter $greeter,
    ) {}

    public function __invoke(): Response
    {
        return Response::text($this->greeter->greet());
    }
}
