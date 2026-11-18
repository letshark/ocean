<?php

declare(strict_types=1);

namespace Ocean\TestApps\Hello;

use Ocean\Routing\Route;
use Ocean\Worker\Frame\ResponseFrame;

/** An Action without parameters. */
#[Route('GET', '/hello')]
final readonly class Hello
{
    public function __invoke(): ResponseFrame
    {
        return new ResponseFrame(200, [['content-type', 'text/plain; charset=utf-8']], 'Hello from an Action');
    }
}
