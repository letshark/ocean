<?php

declare(strict_types=1);

// The request handler of the hello app's artifact, in the shape `sea build`
// will generate (plan step 14); written by hand until then. Route N here is
// route N of the manifest's table, which the tests write from the same
// list: each route takes its Action from the container (Container.php),
// worker-scoped as a property, request-scoped from a method given the
// Request, and calls __invoke with the route's parameters in path order,
// each read with its type, and the Request first when the Action asks for
// it. No reflection, no lookup by name: the build resolved every class,
// and every call is one `sea check` can type (gate 1).
//
// ROUTES states the parameter types each Action takes, and the request's
// parameters must be exactly those: a manifest and a handler that were not
// built together fail loudly instead of reaching the wrong Action. (Two
// routes with the same types swapped still match; the build id, derived
// from the table by `sea build`, is what rules that out.)

namespace Ocean\Artifact;

use Ocean\Http\Request;
use Ocean\Http\Response;
use Ocean\TestApps\Hello\Hello;
use Ocean\TestApps\Hello\Orders\PlaceOrder\PlaceOrderAction;
use Ocean\TestApps\Hello\Orders\ShowOrder\ShowOrderAction;
use Ocean\TestApps\Hello\Tags\ShowTagPage;
use Ocean\Worker\Frame\RequestFrame;
use Ocean\Worker\Frame\ResponseFrame;
use Ocean\Worker\RequestHandler;

final readonly class Routes implements RequestHandler
{
    /** The build id, the same as the manifest's. */
    public const string BUILD = 'hello-1';

    /**
     * Each route's Action and the types of its parameters, in path order.
     *
     * @var array<int, array{class-string, list<'int'|'string'>}>
     */
    private const array ROUTES = [
        0 => [Hello::class, []],
        1 => [ShowOrderAction::class, ['int']],
        2 => [ShowOrderAction::class, ['int']],
        3 => [ShowTagPage::class, ['string', 'int']],
        4 => [PlaceOrderAction::class, []],
    ];

    public function __construct(
        private Container $container,
    ) {}

    public function handle(RequestFrame $request): ResponseFrame
    {
        return $this->dispatch($request)->toFrame();
    }

    private function dispatch(RequestFrame $frame): Response
    {
        self::check($frame);
        $c = $this->container;

        return match ($frame->route) {
            0 => $c->hello(Request::fromFrame($frame))(),
            1, 2 => $c->showOrderAction(Request::fromFrame($frame))(self::intParam($frame, 0)),
            3 => ($c->showTagPage)(self::stringParam($frame, 0), self::intParam($frame, 1)),
            4 => ($c->placeOrderAction)(Request::fromFrame($frame)),
            default => throw self::notInBuild($frame),
        };
    }

    /**
     * That the route is in this build and the request's parameters are
     * exactly the types its Action takes.
     */
    private static function check(RequestFrame $frame): void
    {
        [$action, $types] = self::ROUTES[$frame->route] ?? throw self::notInBuild($frame);
        $got = array_map(get_debug_type(...), $frame->params);
        if ($got !== $types) {
            throw new \LogicException(\sprintf(
                'route %d calls %s(%s) but the request has (%s): the manifest and Routes.php are not from the same build',
                $frame->route,
                $action,
                implode(', ', $types),
                implode(', ', $got),
            ));
        }
    }

    /** The parameter at $index, which check() found to be an int. */
    private static function intParam(RequestFrame $frame, int $index): int
    {
        $value = $frame->params[$index] ?? null;

        return \is_int($value) ? $value : throw self::notInBuild($frame);
    }

    /** The parameter at $index, which check() found to be a string. */
    private static function stringParam(RequestFrame $frame, int $index): string
    {
        $value = $frame->params[$index] ?? null;

        return \is_string($value) ? $value : throw self::notInBuild($frame);
    }

    private static function notInBuild(RequestFrame $frame): \LogicException
    {
        return new \LogicException(\sprintf(
            'route %d is not in build %s: the manifest and Routes.php are not from the same build',
            $frame->route,
            self::BUILD,
        ));
    }
}
