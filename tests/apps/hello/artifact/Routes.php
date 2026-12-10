<?php

declare(strict_types=1);

// The request handler of the hello app's artifact, in the shape `sea build`
// will generate (plan step 14); written by hand until then. Route N here is
// route N of the manifest's table, which the tests write from the same
// list: each route takes its Action from the container (Container.php),
// worker-scoped as a property, request-scoped from a method given the
// Request, and calls __invoke with the route's parameters in path order,
// and the Request first when the Action asks for it. No reflection, no
// lookup by name: the build resolved every class.
//
// Each arm states the parameter types its Action takes, and the request's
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

    public function __construct(
        private Container $container,
    ) {}

    public function handle(RequestFrame $frame): ResponseFrame
    {
        return $this->dispatch($frame)->toFrame();
    }

    private function dispatch(RequestFrame $frame): Response
    {
        $c = $this->container;

        return match ($frame->route) {
            0 => $c->hello(Request::fromFrame($frame))(...self::params($frame, Hello::class, [])),
            1, 2 => $c->showOrderAction(Request::fromFrame($frame))(...self::params($frame, ShowOrderAction::class, ['int'])),
            3 => ($c->showTagPage)(...self::params($frame, ShowTagPage::class, ['string', 'int'])),
            4 => ($c->placeOrderAction)(Request::fromFrame($frame), ...self::params($frame, PlaceOrderAction::class, [])),
            default => throw new \LogicException(\sprintf(
                'route %d is not in build %s: the manifest and Routes.php are not from the same build',
                $frame->route,
                self::BUILD,
            )),
        };
    }

    /**
     * The request's parameters, when their types are exactly $types.
     *
     * @param class-string           $action
     * @param list<'int'|'string'>   $types
     *
     * @return list<int|string>
     */
    private static function params(RequestFrame $frame, string $action, array $types): array
    {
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

        return $frame->params;
    }
}
