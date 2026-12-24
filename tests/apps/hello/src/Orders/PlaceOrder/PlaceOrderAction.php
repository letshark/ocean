<?php

declare(strict_types=1);

namespace Ocean\TestApps\Hello\Orders\PlaceOrder;

use Ocean\Http\Request;
use Ocean\Http\Response;
use Ocean\Routing\Route;

/**
 * An endpoint that reads the request body: the Action takes the Request,
 * turns it into input, and hands the domain's Result to the Responder.
 */
#[Route('POST', '/orders')]
final readonly class PlaceOrderAction
{
    public function __construct(
        private PlaceOrderHandler $handler,
        private PlaceOrderResponder $responder,
    ) {}

    public function __invoke(Request $request): Response
    {
        return $this->responder->respond(
            PlaceOrderInput::fromJson($request->body)->andThen($this->handler->handle(...)),
        );
    }
}
