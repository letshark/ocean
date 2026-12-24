<?php

declare(strict_types=1);

namespace Ocean\Di;

/**
 * Declares that this class is the implementation the container uses
 * wherever $interface is asked for, usually a domain port:
 *
 *     #[Binds(OrderRepository::class)]
 *     final readonly class SqlOrderRepository implements OrderRepository
 *
 * `sea build` reads it from the source and writes the binding into the
 * compiled container (plan step 12); nothing reads it at run time. Two
 * classes binding the same interface, or an interface asked for with no
 * binding, are build errors (step 14). A class that implements several
 * ports repeats the attribute.
 */
#[\Attribute(\Attribute::TARGET_CLASS | \Attribute::IS_REPEATABLE)]
final readonly class Binds
{
    /**
     * @param class-string $interface
     */
    public function __construct(
        public string $interface,
    ) {}
}
