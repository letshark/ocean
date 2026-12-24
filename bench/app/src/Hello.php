<?php

declare(strict_types=1);

namespace App;

use Ocean\Http\Response;
use Ocean\Routing\Route;

/**
 * The hello-world Action of the benchmark gate: the same body every
 * comparison stack answers.
 */
#[Route('GET', '/hello')]
final readonly class Hello
{
    public function __invoke(): Response
    {
        return Response::text('Hello, World!');
    }
}
