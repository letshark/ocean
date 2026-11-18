<?php

declare(strict_types=1);

namespace Ocean\TestApps\Hello\Orders;

use Ocean\Routing\Route;
use Ocean\Worker\Frame\ResponseFrame;

/**
 * An Action with an int parameter, on two routes. The answer names the
 * parameter's PHP type, so a test sees that it arrived as an int.
 */
#[Route('GET', '/orders/{id}')]
#[Route('GET', '/o/{id}')]
final readonly class ShowOrder
{
    public function __invoke(int $id): ResponseFrame
    {
        return new ResponseFrame(200, [], \sprintf('order %d (%s)', $id, get_debug_type($id)));
    }
}
