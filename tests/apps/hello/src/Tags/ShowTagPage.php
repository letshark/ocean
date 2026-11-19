<?php

declare(strict_types=1);

namespace Ocean\TestApps\Hello\Tags;

use Ocean\Http\Response;
use Ocean\Routing\Route;

/** An Action with a string and an int parameter, in path order. */
#[Route('GET', '/tags/{tag}/{page}')]
final readonly class ShowTagPage
{
    public function __invoke(string $tag, int $page): Response
    {
        return Response::text("tag {$tag}, page {$page}");
    }
}
