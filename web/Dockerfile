# syntax=docker/dockerfile:1

FROM python:3.12-alpine AS builder
WORKDIR /src
COPY scripts/build-web.py ./scripts/build-web.py
COPY plugins ./plugins
COPY web/public ./web/public
ARG MACLIVE_BASE_URL=https://maclive.archeanz.com
ENV MACLIVE_BASE_URL=${MACLIVE_BASE_URL}
RUN python3 scripts/build-web.py

FROM nginx:1.29-alpine
LABEL org.opencontainers.image.source="https://github.com/iarchean/maclive"
LABEL org.opencontainers.image.description="MacLive Landing Page & Open Plugin Registry"
RUN rm -f /etc/nginx/conf.d/default.conf
COPY web/nginx.conf /etc/nginx/conf.d/maclive.conf
COPY --from=builder /src/web/dist /usr/share/nginx/html
EXPOSE 8080
CMD ["nginx", "-g", "daemon off;"]
