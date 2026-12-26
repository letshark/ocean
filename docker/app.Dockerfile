# syntax=docker/dockerfile:1@sha256:4edf897a3ffa55b89f906fc8cc78afdb3f1834cc9c7083565e611a8a7d5fe99e
#
# The application the production images are checked with (docker/app),
# built as docker/production.Dockerfile tells an application to be, but
# that Composer installs Ocean from this checkout, where an application
# gets it from Packagist. Built from the repository root, on the images
# built first:
#
#   docker build -f docker/app.Dockerfile -t ocean-app .
#   docker build -f docker/app.Dockerfile --build-arg OCEAN_RUNTIME=ocean:slim -t ocean-app:slim .
#   bash docker/check-image.sh ocean-app

ARG OCEAN_BUILD=ocean:build
ARG OCEAN_RUNTIME=ocean:runtime

FROM ${OCEAN_BUILD} AS build
# The package as Composer would download it (the repository's
# export-ignore leaves composer.json, src/ and stubs/), at /ocean, the path
# repository docker/app/composer.json names. No package comes from
# Packagist. Without a lock file, since this checkout changes with every
# commit, `update` resolves what an application's `install` reads from
# its lock.
COPY composer.json /ocean/composer.json
COPY src /ocean/src
COPY stubs /ocean/stubs
COPY docker/app/composer.json ./
RUN composer update --no-dev --classmap-authoritative --no-interaction --no-progress
COPY docker/app/src ./src
RUN composer dump-autoload --no-dev --classmap-authoritative && sea build

FROM ${OCEAN_RUNTIME}
COPY --from=build /app/vendor /app/vendor
COPY --from=build /app/src /app/src
COPY --from=build /app/build /app/build
