<?php

declare(strict_types=1);

namespace Ocean\Di;

/**
 * Marks a service the container builds anew for each request, because it
 * holds something of that request (the Request itself, a value read from
 * it).
 *
 * Every other service is built once per worker and shared by the requests
 * it serves: cheap, and safe because services are `final readonly` and keep
 * no state. Request scope spreads: whatever depends on a request-scoped
 * service, or on the Request, is built per request too, so a worker-scoped
 * service never holds one request's data into the next.
 */
#[\Attribute(\Attribute::TARGET_CLASS)]
final readonly class RequestScoped {}
