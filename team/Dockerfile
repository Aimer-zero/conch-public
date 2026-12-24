FROM python:3.12-slim
RUN useradd --uid 10001 --create-home conch && mkdir /data && chown conch:conch /data && chmod 700 /data
WORKDIR /app
COPY server.py cluster_access.py /app/
USER 10001:10001
EXPOSE 7341
ENTRYPOINT ["python", "/app/server.py", "--db", "/data/team.db"]
CMD ["serve", "--bind", "0.0.0.0"]
