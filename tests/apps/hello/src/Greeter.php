<?php

declare(strict_types=1);

namespace Ocean\TestApps\Hello;

use Ocean\Di\Env;
use Ocean\Di\RequestScoped;
use Ocean\Http\Request;

/**
 * A request-scoped service: it holds the request, so the container builds
 * one per request, and with it the Action that uses it. The greeting comes
 * from the environment, read once when the worker boots.
 */
#[RequestScoped]
final readonly class Greeter
{
    public function __construct(
        private Request $request,
        #[Env('HELLO_GREETING')]
        private string $greeting,
    ) {}

    public function greet(): string
    {
        $name = $this->request->queryParam('name') ?? 'an Action';

        return "{$this->greeting} from {$name}";
    }
}
