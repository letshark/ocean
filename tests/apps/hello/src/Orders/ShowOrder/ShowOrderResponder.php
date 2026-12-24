<?php

declare(strict_types=1);

namespace Ocean\TestApps\Hello\Orders\ShowOrder;

use Ocean\Di\RequestScoped;
use Ocean\Http\Request;
use Ocean\Http\Response;
use Ocean\Result;
use Ocean\TestApps\Hello\Orders\Domain\Order;
use Ocean\TestApps\Hello\Orders\Domain\OrderError;

/**
 * Turns the Handler's Result into a response, in the form the client asks
 * for: plain text when its Accept header prefers `text/plain` to
 * `application/json`, JSON otherwise. It holds the request, so it is
 * request-scoped, and so is the Action that uses it; the Handler it is
 * paired with stays worker-scoped.
 *
 * The match over OrderError names every case: a new case is a missing
 * arm, which the build will refuse (and PHP fails on with
 * UnhandledMatchError meanwhile).
 */
#[RequestScoped]
final readonly class ShowOrderResponder
{
    public function __construct(
        private Request $request,
    ) {}

    /**
     * @param Result<Order, OrderError> $result
     */
    public function respond(int $id, Result $result): Response
    {
        return $result->match(
            ok: fn (Order $order): Response => $this->wantsText()
                ? Response::text("order {$order->id}: {$order->quantity} items")
                : Response::json(['id' => $order->id, 'quantity' => $order->quantity]),
            err: static fn (OrderError $error): Response => match ($error) {
                OrderError::NotFound => Response::text("order {$id} not found", 404),
                OrderError::Cancelled => Response::text("order {$id} was cancelled", 410),
            },
        );
    }

    /**
     * Whether the client gives `text/plain` a higher quality than JSON.
     * Without an Accept header, or on a tie, it does not.
     */
    private function wantsText(): bool
    {
        $accept = $this->request->header('accept') ?? '';

        return self::quality($accept, 'text', 'plain') > self::quality($accept, 'application', 'json');
    }

    /**
     * The quality (`q`, 1 by default) that $accept gives $type/$subtype,
     * from the most specific range naming it: `type/subtype`, then
     * `type/*`, then the range for every type; 0 when none does (RFC 9110,
     * section 12.5.1).
     */
    private static function quality(string $accept, string $type, string $subtype): float
    {
        $specificity = -1;
        $quality = 0.0;
        foreach (explode(',', $accept) as $range) {
            $parameters = explode(';', $range);
            $matches = match (strtolower(trim(array_shift($parameters)))) {
                "{$type}/{$subtype}" => 2,
                "{$type}/*" => 1,
                '*/*' => 0,
                default => -1,
            };
            if ($matches <= $specificity) {
                continue;
            }
            $specificity = $matches;
            $quality = 1.0;
            foreach ($parameters as $parameter) {
                $pair = explode('=', $parameter, 2);
                if (strtolower(trim($pair[0])) === 'q') {
                    $value = trim($pair[1] ?? '');
                    $quality = is_numeric($value) ? (float) $value : 0.0;
                }
            }
        }

        return $quality;
    }
}
