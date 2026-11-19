<?php

declare(strict_types=1);

namespace Ocean\TestApps\Hello;

use Ocean\Http\Response;
use Ocean\Routing\Route;

/** An Action without parameters. */
#[Route('GET', '/hello')]
final readonly class Hello
{
    public function __invoke(): Response
    {
        return Response::text('Hello from an Action');
    }
}
