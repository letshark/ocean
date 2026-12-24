<?php

declare(strict_types=1);

namespace Fixture\FiberBad;

function start(): void
{
    $fiber = new \Fiber(42); // expect: invalid-argument
    $fiber->begin(); // expect: non-existent-method
}
