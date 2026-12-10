<?php

declare(strict_types=1);

// The container of the hello app's artifact, in the shape `sea build` will
// generate (plan steps 12 and 14); written by hand until then. The build
// resolved every constructor from its declared types:
// - an interface becomes the class that #[Binds] it
//   (OrderRepository -> InMemoryOrderRepository);
// - an #[Env] parameter is read from the environment at boot, and every
//   variable that is missing or malformed is reported at once;
// - a #[RequestScoped] class, and whatever depends on one or on the
//   Request, is built per request by a method taking the Request; the rest
//   is built once, here, when the worker boots, and shared. A worker-scoped
//   service that a request-scoped chain needs is kept as a private
//   property, so it stays one per worker.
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
        public PlaceOrderAction $placeOrderAction,
        public ShowTagPage $showTagPage,
        // Worker-scoped services that request-scoped chains need.
        private ShowOrderHandler $showOrderHandler,
        // #[Env] values that request-scoped services need.
        private string $helloGreeting,
    ) {}

    /**
     * Reads the environment and builds the worker-scoped services; when
     * variables are missing or malformed, returns every one of them.
     *
     * @return self|non-empty-list<EnvFailure>
     */
    public static function boot(Environment $env): self|array
    {
        $helloGreeting = $env->string('HELLO_GREETING');
        $helloMaxQuantity = $env->int('HELLO_MAX_QUANTITY');
        if (!\is_string($helloGreeting) || !\is_int($helloMaxQuantity)) {
            return Environment::failures($helloGreeting, $helloMaxQuantity);
        }

        $orderRepository = new InMemoryOrderRepository();

        return new self(
            new PlaceOrderAction(new PlaceOrderHandler($orderRepository, $helloMaxQuantity), new PlaceOrderResponder()),
            new ShowTagPage(),
            new ShowOrderHandler($orderRepository),
            $helloGreeting,
        );
    }

    /** Request scope: Hello depends on Greeter, which holds the Request. */
    public function hello(Request $request): Hello
    {
        return new Hello(new Greeter($request, $this->helloGreeting));
    }

    /**
     * Request scope: the Responder holds the Request; the Handler is the
     * worker's own, with the repository it shares with PlaceOrder.
     */
    public function showOrderAction(Request $request): ShowOrderAction
    {
        return new ShowOrderAction($this->showOrderHandler, new ShowOrderResponder($request));
    }
}
