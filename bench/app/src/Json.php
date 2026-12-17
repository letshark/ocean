<?php

declare(strict_types=1);

namespace App;

use Ocean\Http\Response;
use Ocean\Routing\Route;

/**
 * The JSON Action of the benchmarks: a document of about 1 KB from a
 * service the container injects.
 */
#[Route('GET', '/json')]
final readonly class Json
{
    public function __construct(
        private Catalog $catalog,
    ) {}

    public function __invoke(): Response
    {
        return Response::json(['message' => 'Hello, World!', 'items' => $this->catalog->items()]);
    }
}
