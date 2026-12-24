<?php

declare(strict_types=1);

namespace Ocean\TestApps\Hello\Orders\ShowOrder;

use Ocean\Http\Response;
use Ocean\Routing\Route;

/**
 * The endpoint: typed input from the route, the domain call, the response.
 * Nothing else happens here (ADR-0003). The same Action answers two routes.
 */
#[Route('GET', '/orders/{id}')]
#[Route('GET', '/o/{id}')]
final readonly class ShowOrderAction
{
    public function __construct(
        private ShowOrderHandler $handler,
        private ShowOrderResponder $responder,
    ) {}

    public function __invoke(int $id): Response
    {
        return $this->responder->respond($id, $this->handler->handle($id));
    }
}
