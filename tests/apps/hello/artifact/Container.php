<?php

declare(strict_types=1);

// The container of the hello app's artifact, in the shape `sea build` will
// generate (plan steps 12 and 14); written by hand until then. The build
// resolved every constructor from its declared types:
// - an interface becomes the class that #[Binds] it
//   (OrderRepository -> InMemoryOrderRepository);
// - an #[Env] parameter is read from the environment at boot;
// - a #[RequestScoped] class, and whatever depends on one or on the
//   Request, is built per request by a method taking the Request; the rest
//   is built once, here, when the worker boots, and shared.
// No reflection, no lookup by name, no service locator: plain `new`.

namespace Ocean\Artifact;

use Ocean\Di\EnvFailure;
use Ocean\Di\Environment;
use Ocean\Http\Request;
use Ocean\TestApps\Hello\Greeter;
use Ocean\TestApps\Hello\Hello;
use Ocean\TestApps\Hello\Orders\Infra\InMemoryOrderRepository;
use Ocean\TestApps\Hello\Orders\PlaceOrder\PlaceOrderAction;
use Ocean\TestApps\Hello\Orders\PlaceOrder\PlaceOrderHandler;
use Ocean\TestApps\Hello\Orders\PlaceOrder\PlaceOrderResponder;
use Ocean\TestApps\Hello\Orders\ShowOrder\ShowOrderAction;
use Ocean\TestApps\Hello\Orders\ShowOrder\ShowOrderHandler;
use Ocean\TestApps\Hello\Orders\ShowOrder\ShowOrderResponder;
use Ocean\TestApps\Hello\Tags\ShowTagPage;

final readonly class Container
{
    private function __construct(
        // Worker scope: built at boot, shared by every request.
        public ShowOrderAction $showOrderAction,
        public PlaceOrderAction $placeOrderAction,
        public ShowTagPage $showTagPage,
        // #[Env] values that request-scoped services need.
        private string $helloGreeting,
    ) {}

    /**
     * Builds the worker-scoped services and reads the environment; the
     * first variable that is missing or malformed is returned instead.
     */
    public static function boot(Environment $env): self|EnvFailure
    {
        $helloGreeting = $env->string('HELLO_GREETING');
        if ($helloGreeting instanceof EnvFailure) {
            return $helloGreeting;
        }
        $helloMaxQuantity = $env->int('HELLO_MAX_QUANTITY');
        if ($helloMaxQuantity instanceof EnvFailure) {
            return $helloMaxQuantity;
        }

        $orderRepository = new InMemoryOrderRepository();

        return new self(
            new ShowOrderAction(new ShowOrderHandler($orderRepository), new ShowOrderResponder()),
            new PlaceOrderAction(new PlaceOrderHandler($orderRepository, $helloMaxQuantity), new PlaceOrderResponder()),
            new ShowTagPage(),
            $helloGreeting,
        );
    }

    /** Request scope: Hello depends on Greeter, which holds the Request. */
    public function hello(Request $request): Hello
    {
        return new Hello(new Greeter($request, $this->helloGreeting));
    }
}
