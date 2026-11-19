<?php

declare(strict_types=1);

namespace Ocean\Tests\Routing;

use Ocean\Artifact\Routes;
use Ocean\Routing\Route;
use Ocean\TestApps\Hello\Hello;
use Ocean\TestApps\Hello\Orders\PlaceOrder\PlaceOrderAction;
use Ocean\TestApps\Hello\Orders\ShowOrder\ShowOrderAction;
use Ocean\TestApps\Hello\Tags\ShowTagPage;
use Ocean\Worker\Frame\RequestFrame;
use PHPUnit\Framework\Attributes\CoversClass;
use PHPUnit\Framework\TestCase;

require_once \dirname(__DIR__, 2) . '/apps/hello/artifact/Routes.php';

/**
 * The Route attribute as `sea build` will read it (here through
 * reflection, which only the tests use), and the hello app's compiled
 * handler, which calls an Action by route id.
 */
#[CoversClass(Route::class)]
final class RouteTest extends TestCase
{
    public function testIsAClassAttributeAnActionMayRepeat(): void
    {
        $attribute = (new \ReflectionClass(Route::class))->getAttributes(\Attribute::class)[0]->newInstance();

        self::assertSame(\Attribute::TARGET_CLASS | \Attribute::IS_REPEATABLE, $attribute->flags);
    }

    public function testTheHelloAppDeclaresItsRoutes(): void
    {
        self::assertSame([['GET', '/hello']], self::routesOf(Hello::class));
        self::assertSame([['GET', '/orders/{id}'], ['GET', '/o/{id}']], self::routesOf(ShowOrderAction::class));
        self::assertSame([['POST', '/orders']], self::routesOf(PlaceOrderAction::class));
        self::assertSame([['GET', '/tags/{tag}/{page}']], self::routesOf(ShowTagPage::class));
    }

    public function testTheCompiledHandlerCallsTheActionOfTheRouteId(): void
    {
        $routes = new Routes();

        self::assertSame('Hello from an Action', $routes->handle(self::request(0, []))->body);
        self::assertSame('{"id":42,"quantity":2}', $routes->handle(self::request(1, [42]))->body);
        self::assertSame(410, $routes->handle(self::request(2, [7]))->status);
        self::assertSame('tag café, page 3', $routes->handle(self::request(3, ['café', 3]))->body);

        $placed = $routes->handle(new RequestFrame(1, 4, [], 'POST', '/orders', [], '{"quantity":3}'));
        self::assertSame([201, '{"id":100,"quantity":3}'], [$placed->status, $placed->body]);
    }

    public function testARouteOrParameterTheBuildDoesNotKnowIsALogicError(): void
    {
        $routes = new Routes();

        // An unknown id; a type, a count or an order the Action does not
        // take, including an extra parameter for an Action that takes none,
        // as a swapped table sends it.
        foreach ([[5, []], [1, ['42']], [3, [3, 'café']], [1, []], [1, [1, 2]], [0, [42]], [4, [1]]] as [$route, $params]) {
            try {
                $routes->handle(self::request($route, $params));
                self::fail("route {$route} was answered");
            } catch (\LogicException $error) {
                self::assertStringEndsWith(': the manifest and Routes.php are not from the same build', $error->getMessage());
            }
        }

        try {
            $routes->handle(self::request(3, [42, 'x']));
            self::fail('route 3 was answered');
        } catch (\LogicException $error) {
            self::assertStringStartsWith(
                'route 3 calls Ocean\TestApps\Hello\Tags\ShowTagPage(string, int) but the request has (int, string)',
                $error->getMessage(),
            );
        }
    }

    /**
     * @param class-string $action
     *
     * @return list<array{string, string}>
     */
    private static function routesOf(string $action): array
    {
        return array_map(
            static function (\ReflectionAttribute $attribute): array {
                $route = $attribute->newInstance();
                self::assertInstanceOf(Route::class, $route);

                return [$route->method, $route->path];
            },
            (new \ReflectionClass($action))->getAttributes(Route::class),
        );
    }

    /** @param list<int|string> $params */
    private static function request(int $route, array $params): RequestFrame
    {
        return new RequestFrame(1, $route, $params, 'GET', '/', [], '');
    }
}
