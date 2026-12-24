<?php

declare(strict_types=1);

namespace App;

use Ocean\Http\Response;
use Ocean\Routing\Route;

/**
 * JSON through ext-json, and the PHP the workers run, as they see it.
 */
#[Route('GET', '/json')]
final readonly class Json
{
    public function __invoke(): Response
    {
        return Response::json([
            'message' => 'Hello, World!',
            'php' => PHP_VERSION,
            'jit' => (opcache_get_status(false)['jit']['on'] ?? false) === true,
        ]);
    }
}
