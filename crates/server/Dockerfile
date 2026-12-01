FROM debian:bookworm-slim
ARG VERSION
LABEL org.opencontainers.image.version=$VERSION \
      org.opencontainers.image.source="https://github.com/YohoCX/detached"
COPY detached-server /usr/bin/detached-server
RUN install -d -m 0700 -o 65532 -g 65532 /var/lib/detached-server
USER 65532:65532
EXPOSE 443/tcp 7842/udp
ENTRYPOINT ["/usr/bin/detached-server"]
