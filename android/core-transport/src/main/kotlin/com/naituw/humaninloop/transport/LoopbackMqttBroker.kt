package com.naituw.humaninloop.transport

import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.receiveAsFlow
import java.io.IOException

/** A synchronous, socket-free broker. Supplying accounts enables the AskHuman per-user namespace ACL. */
class LoopbackMqttBroker(private val accounts: Map<String, String>? = null) {
    private class Session(val config: MqttConfig) {
        val filters = mutableSetOf<String>()
        var lastId = 0

        fun nextId(): Int {
            lastId = lastId % 65535 + 1
            return lastId
        }
    }

    private val sessions = mutableMapOf<LocalMqttClient, Session>()
    private val retained = sortedMapOf<String, ByteArray>()

    fun makeClient(onTraffic: (MqttTraffic) -> Unit = {}) = LocalMqttClient(this, onTraffic)

    @Synchronized
    fun retainedPayload(topic: String) = retained[topic]?.copyOf()

    private fun allowed(config: MqttConfig, topic: String) =
        accounts == null || topic.startsWith("ah/${config.username}/")

    @Synchronized
    internal fun connect(client: LocalMqttClient, config: MqttConfig) {
        disconnect(client, abrupt = false)
        MqttPackets.encode(config.connectPacket())
        val refusal = when {
            accounts != null && accounts[config.username] != config.password -> MqttPacket.ConnAck(4)
            config.willTopic != null && !allowed(config, config.willTopic) -> MqttPacket.ConnAck(5)
            else -> null
        }
        if (refusal != null) {
            client.emit(MqttEvent.Disconnected(refusal))
            return
        }
        val previous = sessions.entries.firstOrNull { it.value.config.clientId == config.clientId }
        if (previous != null) disconnect(previous.key, abrupt = true)
        sessions[client] = Session(config.copy(willPayload = config.willPayload?.copyOf()))
        client.emit(MqttEvent.Connected(MqttTransportVia.PLAINTEXT_LOOPBACK))
    }

    @Synchronized
    internal fun disconnect(client: LocalMqttClient, abrupt: Boolean) {
        val config = sessions.remove(client)?.config ?: return
        if (abrupt && config.willTopic != null) {
            route(config.willTopic, requireNotNull(config.willPayload), true)
        }
        client.emit(MqttEvent.Disconnected(if (abrupt) "Connection lost" else "Closed"))
    }

    @Synchronized
    internal fun subscribe(client: LocalMqttClient, filters: List<String>): Boolean {
        val session = sessions[client] ?: throw IOException("MQTT subscription interrupted")
        MqttPackets.encode(MqttPacket.Subscribe(session.nextId(), filters))
        val accepted = filters.filter { allowed(session.config, it) }
        session.filters.addAll(accepted)
        for ((topic, payload) in retained) {
            if (accepted.any { topicMatches(it, topic) }) client.deliver(topic, payload, true)
        }
        return accepted.size == filters.size
    }

    @Synchronized
    internal fun unsubscribe(client: LocalMqttClient, filters: List<String>): Boolean {
        val session = sessions[client] ?: return false
        MqttPackets.encode(MqttPacket.Unsubscribe(session.nextId(), filters))
        session.filters.removeAll(filters.toSet())
        return true
    }

    @Synchronized
    internal fun publish(client: LocalMqttClient, topic: String, payload: ByteArray, retain: Boolean): Int? {
        val session = sessions[client] ?: return null
        if (!allowed(session.config, topic)) return null
        val id = session.nextId()
        MqttPackets.encode(MqttPacket.Publish(topic, payload, retain, id))
        route(topic, payload, retain)
        client.acknowledge(id, payload.size)
        return id
    }

    @Synchronized
    internal fun setPingInterval(client: LocalMqttClient, seconds: Int?) {
        sessions[client]?.config?.pingInterval(seconds)
    }

    private fun route(topic: String, payload: ByteArray, retain: Boolean) {
        if (retain) {
            if (payload.isEmpty()) retained.remove(topic) else retained[topic] = payload.copyOf()
        }
        // RETAIN is set on subscription replay only, including when a live publish updates the store.
        for ((client, session) in sessions) {
            if (session.filters.any { topicMatches(it, topic) }) client.deliver(topic, payload, false)
        }
    }
}

internal fun topicMatches(filter: String, topic: String): Boolean {
    if (topic.startsWith('$') && !filter.startsWith('$')) return false
    val levels = filter.split('/')
    val parts = topic.split('/')
    for ((index, level) in levels.withIndex()) {
        if (level == "#") return index == levels.lastIndex
        if (index >= parts.size || (level != "+" && level != parts[index])) return false
    }
    return levels.size == parts.size
}

/** Publishes and acknowledgements complete inline, without clocks or network I/O. */
class LocalMqttClient(
    private val broker: LoopbackMqttBroker,
    private val onTraffic: (MqttTraffic) -> Unit = {},
) : MqttClient {
    private val notifications = Channel<MqttEvent>(Channel.UNLIMITED)
    override val events = notifications.receiveAsFlow()

    @Volatile
    override var lastSuccessfulVia: MqttTransportVia? = null
        private set

    override suspend fun connect(config: MqttConfig) = broker.connect(this, config)
    override suspend fun disconnect() = broker.disconnect(this, abrupt = false)
    fun drop() = broker.disconnect(this, abrupt = true)

    override suspend fun subscribe(filters: List<String>) = broker.subscribe(this, filters)
    override suspend fun unsubscribe(filters: List<String>) = broker.unsubscribe(this, filters)
    override suspend fun publish(topic: String, payload: ByteArray, retain: Boolean, priority: Boolean) =
        broker.publish(this, topic, payload, retain)

    override suspend fun publishAndAwaitAck(
        topic: String,
        payload: ByteArray,
        retained: Boolean,
        priority: Boolean,
        timeoutMs: Long,
    ): Boolean = timeoutMs > 0 && publish(topic, payload, retained, priority) != null

    override fun setProactivePingIntervalSecs(seconds: Int?) = broker.setPingInterval(this, seconds)

    internal fun emit(event: MqttEvent) {
        if (event is MqttEvent.Connected) lastSuccessfulVia = event.via
        notifications.trySend(event)
    }

    internal fun deliver(topic: String, payload: ByteArray, retained: Boolean) {
        onTraffic(MqttTraffic(bytesIn = payload.size.toLong(), msgsIn = 1))
        emit(MqttEvent.Message(topic, payload.copyOf(), retained))
    }

    internal fun acknowledge(packetId: Int, size: Int) {
        onTraffic(MqttTraffic(bytesOut = size.toLong(), msgsOut = 1))
        emit(MqttEvent.PubAck(packetId))
    }
}
