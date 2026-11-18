<?php

declare(strict_types=1);

namespace Ocean\TestApps\Hello\Tags;

use Ocean\Routing\Route;
use Ocean\Worker\Frame\ResponseFrame;

/** An Action with a string and an int parameter, in path order. */
#[Route('GET', '/tags/{tag}/{page}')]
final readonly class ShowTagPage
{
    public function __invoke(string $tag, int $page): ResponseFrame
    {
        return new ResponseFrame(200, [], "tag {$tag}, page {$page}");
    }
}
