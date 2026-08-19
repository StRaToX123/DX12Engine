struct VSInput {
    float3 position : POSITION;
    float3 normal : NORMAL;
};

struct PSInput {
    float4 position : SV_Position;
    float3 normal : NORMAL;
};

PSInput VSMain(VSInput input) {
    PSInput output;
    output.position = float4(input.position, 1.0f);
    output.normal = input.normal;
    return output;
}

float4 PSMain(PSInput input) : SV_Target {
    return float4(0.8, 0.8, 0.9, 1.0);
}
